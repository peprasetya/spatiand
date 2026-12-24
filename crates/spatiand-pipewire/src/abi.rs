//! As much of PipeWire's C interface as this uses, and its library, loaded by name.
//!
//! Transcribed from PipeWire's headers, of 0.3.48 (Ubuntu 22.04) and of 1.6.2: every structure and every
//! number here is the same in both, but for what is said beside it. They cannot change under the name the
//! library is loaded by (`libpipewire-0.3.so.0`): structures only grow at their end, and each table of
//! functions says how many of them it knows (`version`).

#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::{Mutex, OnceLock};

/// What only the library looks into.
macro_rules! opaque {
    ($($name:ident),*) => { $(#[repr(C)] pub struct $name { _its_own: [u8; 0] })* };
}
opaque!(pw_context, pw_properties, pw_stream, spa_pod);

#[repr(C)]
pub struct spa_dict_item {
    pub key: *const c_char,
    pub value: *const c_char,
}

#[repr(C)]
pub struct spa_dict {
    pub flags: u32,
    pub n_items: u32,
    pub items: *const spa_dict_item,
}

#[repr(C)]
pub struct spa_callbacks {
    pub funcs: *const c_void,
    pub data: *mut c_void,
}

/// What everything that is reached through a connection begins with: its functions, and what they are called on.
#[repr(C)]
pub struct spa_interface {
    pub kind: *const c_char,
    pub version: u32,
    pub cb: spa_callbacks,
}

/// A listener's place in the library's lists: zeroed as it is handed over, and left where it is until what it
/// listens to has been destroyed.
#[repr(C)]
pub struct spa_hook {
    pub link: [*mut c_void; 2],
    pub cb: spa_callbacks,
    pub removed: Option<unsafe extern "C" fn(*mut spa_hook)>,
    pub private: *mut c_void,
}

#[repr(C)]
pub struct pw_loop {
    pub system: *mut c_void,
    pub looped: *mut c_void,
    pub control: *mut spa_interface,
    pub utils: *mut c_void,
}

#[repr(C)]
pub struct spa_loop_control_methods {
    pub version: u32,
    pub get_fd: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub add_hook: *const c_void,
    pub enter: unsafe extern "C" fn(*mut c_void),
    pub leave: unsafe extern "C" fn(*mut c_void),
    pub iterate: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
}

#[repr(C)]
pub struct pw_core_info {
    pub id: u32,
    pub cookie: u32,
    pub user_name: *const c_char,
    pub host_name: *const c_char,
    pub version: *const c_char,
    pub name: *const c_char,
    pub change_mask: u64,
    pub props: *const spa_dict,
}

#[repr(C)]
pub struct pw_core_events {
    pub version: u32,
    pub info: Option<unsafe extern "C" fn(*mut c_void, *const pw_core_info)>,
    pub done: Option<unsafe extern "C" fn(*mut c_void, u32, c_int)>,
    pub ping: *const c_void,
    pub error: Option<unsafe extern "C" fn(*mut c_void, u32, c_int, c_int, *const c_char)>,
    pub remove_id: *const c_void,
    pub bound_id: *const c_void,
    pub add_mem: *const c_void,
    pub remove_mem: *const c_void,
}

#[repr(C)]
pub struct pw_core_methods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut spa_hook, *const pw_core_events, *mut c_void) -> c_int,
    pub hello: *const c_void,
    pub sync: unsafe extern "C" fn(*mut c_void, u32, c_int) -> c_int,
    pub pong: *const c_void,
    pub error: *const c_void,
    pub get_registry: unsafe extern "C" fn(*mut c_void, u32, usize) -> *mut spa_interface,
}

#[repr(C)]
pub struct pw_registry_events {
    pub version: u32,
    pub global: Option<unsafe extern "C" fn(*mut c_void, u32, u32, *const c_char, u32, *const spa_dict)>,
    pub global_remove: Option<unsafe extern "C" fn(*mut c_void, u32)>,
}

#[repr(C)]
pub struct pw_registry_methods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut spa_hook, *const pw_registry_events, *mut c_void) -> c_int,
    pub bind: unsafe extern "C" fn(*mut c_void, u32, *const c_char, u32, usize) -> *mut spa_interface,
}

#[repr(C)]
pub struct pw_node_info {
    pub id: u32,
    pub max_input_ports: u32,
    pub max_output_ports: u32,
    pub change_mask: u64,
    pub n_input_ports: u32,
    pub n_output_ports: u32,
    pub state: c_int,
    pub error: *const c_char,
    pub props: *const spa_dict,
}
pub const NODE_CHANGED_STATE: u64 = 1 << 2;
pub const NODE_CHANGED_PROPS: u64 = 1 << 3;
pub const NODE_RUNNING: c_int = 3;

#[repr(C)]
pub struct pw_node_events {
    pub version: u32,
    pub info: Option<unsafe extern "C" fn(*mut c_void, *const pw_node_info)>,
    pub param: Option<unsafe extern "C" fn(*mut c_void, c_int, u32, u32, u32, *const spa_pod)>,
}

#[repr(C)]
pub struct pw_node_methods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut spa_hook, *const pw_node_events, *mut c_void) -> c_int,
    pub subscribe_params: unsafe extern "C" fn(*mut c_void, *mut u32, u32) -> c_int,
    pub enum_params: unsafe extern "C" fn(*mut c_void, c_int, u32, u32, u32, *const spa_pod) -> c_int,
    pub set_param: unsafe extern "C" fn(*mut c_void, u32, u32, *const spa_pod) -> c_int,
}

#[repr(C)]
pub struct pw_device_info {
    pub id: u32,
    pub change_mask: u64,
}
pub const DEVICE_CHANGED_PARAMS: u64 = 1 << 1;

/// A sound card's. Its methods are, as far as here, a node's.
#[repr(C)]
pub struct pw_device_events {
    pub version: u32,
    pub info: Option<unsafe extern "C" fn(*mut c_void, *const pw_device_info)>,
    pub param: Option<unsafe extern "C" fn(*mut c_void, c_int, u32, u32, u32, *const spa_pod)>,
}
pub type pw_device_methods = pw_node_methods;

#[repr(C)]
pub struct pw_client_info {
    pub id: u32,
    pub change_mask: u64,
    pub props: *const spa_dict,
}

#[repr(C)]
pub struct pw_client_events {
    pub version: u32,
    pub info: Option<unsafe extern "C" fn(*mut c_void, *const pw_client_info)>,
    pub permissions: *const c_void,
}

#[repr(C)]
pub struct pw_client_methods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut spa_hook, *const pw_client_events, *mut c_void) -> c_int,
    /// Told to that client, of something in the graph.
    #[cfg(test)]
    pub error: unsafe extern "C" fn(*mut c_void, u32, c_int, *const c_char) -> c_int,
}

#[repr(C)]
pub struct pw_metadata_events {
    pub version: u32,
    pub property: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_char, *const c_char, *const c_char) -> c_int>,
}

#[repr(C)]
pub struct pw_metadata_methods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut spa_hook, *const pw_metadata_events, *mut c_void) -> c_int,
    pub set_property: unsafe extern "C" fn(*mut c_void, u32, *const c_char, *const c_char, *const c_char) -> c_int,
}

/// The version of each of these interfaces that is asked for: 3 for every one of them.
pub const VERSION: u32 = 3;
pub const ANY: u32 = u32::MAX;

#[repr(C)]
pub struct spa_chunk {
    pub offset: u32,
    pub size: u32,
    pub stride: i32,
    pub flags: i32,
}

#[repr(C)]
pub struct spa_data {
    pub kind: u32,
    pub flags: u32,
    pub fd: i64,
    pub mapoffset: u32,
    pub maxsize: u32,
    pub data: *mut c_void,
    pub chunk: *mut spa_chunk,
}

#[repr(C)]
pub struct spa_buffer {
    pub n_metas: u32,
    pub n_datas: u32,
    pub metas: *mut c_void,
    pub datas: *mut spa_data,
}

#[repr(C)]
pub struct pw_buffer {
    pub buffer: *mut spa_buffer,
    pub user_data: *mut c_void,
    pub size: u64,
    /// How many frames the graph asks for. **Only from 0.3.50 on**: see [`Library::says_how_many`].
    pub requested: u64,
}

/// What a stream's own resampler asks for, and so what is asked for where `requested` is not there.
#[repr(C)]
pub struct spa_io_rate_match {
    pub delay: u32,
    pub size: u32,
}
pub const IO_RATE_MATCH: u32 = 8;

#[repr(C)]
pub struct pw_stream_events {
    pub version: u32,
    pub destroy: *const c_void,
    pub state_changed: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char)>,
    pub control_info: *const c_void,
    pub io_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32)>,
    pub param_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *const spa_pod)>,
    pub add_buffer: *const c_void,
    pub remove_buffer: *const c_void,
    pub process: Option<unsafe extern "C" fn(*mut c_void)>,
    pub drained: *const c_void,
    pub command: *const c_void,
    pub trigger_done: *const c_void,
}

/// The tables handed to the library are never changed, and point at functions.
macro_rules! shared {
    ($($name:ident),*) => { $(unsafe impl Sync for $name {})* };
}
shared!(pw_device_events, pw_core_events, pw_registry_events, pw_node_events, pw_client_events, pw_metadata_events, pw_stream_events);

pub const DIRECTION_INPUT: c_int = 0;
pub const DIRECTION_OUTPUT: c_int = 1;
pub const STREAM_AUTOCONNECT: c_int = 1 << 0;
pub const STREAM_MAP_BUFFERS: c_int = 1 << 2;
pub const STREAM_RT_PROCESS: c_int = 1 << 4;
pub const STREAM_ERROR: c_int = -1;
pub const STREAM_UNCONNECTED: c_int = 0;
pub const STREAM_PAUSED: c_int = 2;

macro_rules! functions {
    ($($name:ident($($argument:ty),*) $(-> $result:ty)?;)*) => {
        /// The library's functions that are called.
        pub struct Library {
            $(pub $name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
            /// The version it says it is of, as text and as three numbers.
            pub version: String,
            pub numbers: (u32, u32, u32),
        }

        impl Library {
            /// SAFETY: `library` is libpipewire's, so that each of these is what its header says.
            unsafe fn of(library: &libloading::Library) -> Result<Library, libloading::Error> {
                $(let $name: unsafe extern "C" fn($($argument),*) $(-> $result)? = *library.get(concat!(stringify!($name), "\0").as_bytes())?;)*
                Ok(Library { $($name,)* version: String::new(), numbers: (0, 0, 0) })
            }
        }
    };
}
functions! {
    pw_init(*mut c_int, *mut *mut *mut c_char);
    pw_get_library_version() -> *const c_char;
    pw_loop_new(*const spa_dict) -> *mut pw_loop;
    pw_loop_destroy(*mut pw_loop);
    pw_context_new(*mut pw_loop, *mut pw_properties, usize) -> *mut pw_context;
    pw_context_destroy(*mut pw_context);
    pw_context_connect(*mut pw_context, *mut pw_properties, usize) -> *mut spa_interface;
    pw_core_disconnect(*mut spa_interface) -> c_int;
    pw_proxy_destroy(*mut spa_interface);
    pw_properties_new_dict(*const spa_dict) -> *mut pw_properties;
    pw_stream_new(*mut spa_interface, *const c_char, *mut pw_properties) -> *mut pw_stream;
    pw_stream_destroy(*mut pw_stream);
    pw_stream_add_listener(*mut pw_stream, *mut spa_hook, *const pw_stream_events, *mut c_void);
    pw_stream_connect(*mut pw_stream, c_int, u32, c_int, *mut *const spa_pod, u32) -> c_int;
    pw_stream_get_state(*mut pw_stream, *mut *const c_char) -> c_int;
    pw_stream_set_active(*mut pw_stream, bool) -> c_int;
    pw_stream_dequeue_buffer(*mut pw_stream) -> *mut pw_buffer;
    pw_stream_queue_buffer(*mut pw_stream, *mut pw_buffer) -> c_int;
}

impl Library {
    /// Whether a buffer says how many frames are asked for ([`pw_buffer::requested`]).
    pub fn says_how_many(&self) -> bool {
        self.numbers >= (0, 3, 50)
    }
}

/// The name it has had in every PipeWire since 0.3.0. (The bare `.so` is the headers' package's.)
const NAME: &str = "libpipewire-0.3.so.0";

/// PipeWire's library, loaded the first time it is there, and why it is not where it is not. Asked again
/// where it was not: PipeWire can be installed under a program that runs.
pub fn library() -> Result<&'static Library, String> {
    static LOADED: OnceLock<Library> = OnceLock::new();
    static LOADING: Mutex<()> = Mutex::new(());
    if let Some(library) = LOADED.get() {
        return Ok(library);
    }
    let _one_at_a_time = LOADING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(library) = LOADED.get() {
        return Ok(library);
    }
    // SAFETY: loading it runs what it does as it is loaded, as it would where it is linked; and what is looked
    // up in it is as its headers say. It is never unloaded: its threads may be running.
    let library = unsafe {
        let file = libloading::Library::new(NAME).map_err(why)?;
        let mut library = Library::of(&file).map_err(why)?;
        (library.pw_init)(std::ptr::null_mut(), std::ptr::null_mut());
        library.version = text((library.pw_get_library_version)()).unwrap_or_default();
        library.numbers = numbers(&library.version);
        std::mem::forget(file);
        library
    };
    Ok(LOADED.get_or_init(|| library))
}

/// libloading says only that it failed, and keeps the loader's own words, which say why, as its source.
fn why(e: libloading::Error) -> String {
    std::error::Error::source(&e).map_or_else(|| e.to_string(), |why| why.to_string())
}

fn numbers(version: &str) -> (u32, u32, u32) {
    let mut parts = version.split(|c: char| !c.is_ascii_digit()).map(|part| part.parse().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    (next(), next(), next())
}

/// A text of the library's, copied.
///
/// SAFETY: it is null, or a text that ends in a zero.
pub unsafe fn text(text: *const c_char) -> Option<String> {
    (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy().into_owned())
}

/// Properties of the library's, copied.
///
/// SAFETY: they are null, or as it hands them out.
pub unsafe fn properties(dict: *const spa_dict) -> crate::Properties {
    let Some(dict) = dict.as_ref().filter(|dict| !dict.items.is_null()) else { return Default::default() };
    let items = std::slice::from_raw_parts(dict.items, dict.n_items as usize);
    items.iter().filter_map(|item| Some((text(item.key)?, text(item.value)?))).collect()
}

/// One of the functions of what a connection has given: `call!(what as its_methods, function, arguments)`.
macro_rules! call {
    ($what:expr => $methods:ty, $function:ident $(, $argument:expr)*) => {{
        let interface: *mut $crate::abi::spa_interface = $what;
        let methods = (*interface).cb.funcs as *const $methods;
        ((*methods).$function)((*interface).cb.data $(, $argument)*)
    }};
}
pub(crate) use call;

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn the_structures_are_laid_out_as_the_headers_have_them() {
        // As a C program built against the headers of 0.3.48 and of 1.6.2 prints them, on 64 bits.
        assert_eq!(size_of::<spa_hook>(), 48);
        assert_eq!((size_of::<spa_data>(), offset_of!(spa_data, data), offset_of!(spa_data, chunk)), (40, 24, 32));
        assert_eq!((offset_of!(pw_node_info, state), offset_of!(pw_node_info, props)), (32, 48));
        assert_eq!(offset_of!(pw_core_info, cookie), 4);
        assert_eq!(offset_of!(pw_client_info, props), 16);
        assert_eq!(offset_of!(pw_buffer, requested), 24);
        assert_eq!(size_of::<pw_stream_events>(), 96);
        assert_eq!(size_of::<pw_core_events>(), 72);
    }

    #[test]
    fn a_version_is_three_numbers() {
        assert_eq!((numbers("1.6.2"), numbers("0.3.48"), numbers("1.4"), numbers("")), ((1, 6, 2), (0, 3, 48), (1, 4, 0), (0, 0, 0)));
    }
}
