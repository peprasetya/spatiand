//! For the tests: a made-up room, which is a compositor of a few lines that speaks what `wl.rs`
//! asks for, and a made-up game, which calls the runtime as the loader has a game call it -- by
//! name, through `xrGetInstanceProcAddr` -- and draws with whatever Vulkan this machine has.

use std::ffi::CString;
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ash::vk::{self, Handle as _};
use openxr_sys::{self as xr, pfn, Handle, Result as R};
use spatiand_proto::pose::{Ring, Slot};
use spatiand_proto::server::spatiand_xr_pose_channel_v1::SpatiandXrPoseChannelV1;
use spatiand_proto::server::spatiand_xr_surface_v1::{self, SpatiandXrSurfaceV1};
use spatiand_proto::server::spatiand_xr_v1::{self, SpatiandXrV1};
use wayland_protocols::wp::linux_dmabuf::zv1::server::{
    zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_v1::{self, ZwpLinuxDmabufV1},
};
use wayland_protocols::xdg::shell::server::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};
use wayland_server::protocol::{wl_buffer, wl_compositor, wl_pointer, wl_region, wl_seat, wl_surface};
use wayland_server::{Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, ListeningSocket, New, Resource};

// ---- the room --------------------------------------------------------------------------------

/// What a room does, set by the test before or while it runs.
#[derive(Default)]
pub struct Manner {
    /// Keep every picture shown: none is given back to be drawn again.
    pub keeps_pictures: AtomicBool,
    /// Close the window, once.
    pub close: AtomicBool,
}

/// What a room was told.
#[derive(Default)]
pub struct Told {
    /// `set_frame_pose`: the token and the quaternion in millionths.
    pub frame_poses: Vec<(u32, [i32; 4])>,
    /// The size of each picture shown, both eyes.
    pub pictures: Vec<(i32, i32)>,
}

struct RoomState {
    manner: Arc<Manner>,
    told: Arc<Mutex<Told>>,
    ring: Arc<Mutex<Ring>>,
    surface: Option<XdgSurface>,
    toplevel: Option<XdgToplevel>,
    configured: bool,
    attached: Option<wl_buffer::WlBuffer>,
    shown: Option<wl_buffer::WlBuffer>,
}

struct Anyone;
impl wayland_server::backend::ClientData for Anyone {}

/// A room, for as long as this is held. One at a time: which one a game finds is said by the
/// environment, which is the whole process's.
pub struct Room {
    pub manner: Arc<Manner>,
    pub told: Arc<Mutex<Told>>,
    ring: Arc<Mutex<Ring>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    _one: MutexGuard<'static, ()>,
}

static ONE: Mutex<()> = Mutex::new(());

/// Wait for something another thread does: whether it came to be so within a few seconds.
pub fn until(what: impl Fn() -> bool) -> bool {
    let until = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if what() {
            return true;
        }
        if std::time::Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// No room to be found while this is held.
pub fn no_room() -> MutexGuard<'static, ()> {
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("WAYLAND_DISPLAY", "/nonexistent/no-room");
    one
}

impl Room {
    pub fn open() -> Room {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let one = no_room();
        let path = std::env::temp_dir().join(format!("xr-room-{}-{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_file(&path);
        let socket = ListeningSocket::bind_absolute(path.clone()).expect("a socket for the made-up room");
        std::env::set_var("WAYLAND_DISPLAY", &path);
        let ring = Arc::new(Mutex::new(Ring::new(c"rig-poses").expect("a pose ring")));
        let (manner, told, stop) = (Arc::new(Manner::default()), Arc::new(Mutex::new(Told::default())), Arc::new(AtomicBool::new(false)));
        let state = RoomState {
            manner: manner.clone(),
            told: told.clone(),
            ring: ring.clone(),
            surface: None,
            toplevel: None,
            configured: false,
            attached: None,
            shown: None,
        };
        let thread = {
            let stop = stop.clone();
            std::thread::spawn(move || run(socket, state, stop))
        };
        Room { manner, told, ring, stop, thread: Some(thread), _one: one }
    }

    /// A head turned `yaw` radians to the left, now.
    pub fn head(&self, yaw: f32) {
        let turn = glam::Quat::from_rotation_y(yaw).to_array();
        let mut slot = Slot { sample_ns: crate::time::now_ns(), head_orientation: turn, reserved: 1, ..Slot::default() };
        slot.predicted_ns = slot.sample_ns + 10_000_000;
        for (eye, x) in slot.eye.iter_mut().zip([-0.03, 0.03]) {
            eye.orientation = turn;
            eye.position = [x, 0.0, 0.0];
            eye.fov = [-0.4, 0.4, 0.2, -0.2];
        }
        self.ring.lock().unwrap().write(slot);
    }

    /// Whether `what` comes to be so of what the room was told, in a few seconds.
    pub fn is_told(&self, what: impl Fn(&Told) -> bool) -> bool {
        until(|| what(&self.told.lock().unwrap_or_else(|e| e.into_inner())))
    }

    /// The room goes, with every connection to it.
    pub fn gone(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.gone();
        std::env::set_var("WAYLAND_DISPLAY", "/nonexistent/no-room");
    }
}

fn run(socket: ListeningSocket, mut state: RoomState, stop: Arc<AtomicBool>) {
    let mut display: Display<RoomState> = Display::new().unwrap();
    let mut handle = display.handle();
    handle.create_global::<RoomState, wl_compositor::WlCompositor, ()>(4, ());
    handle.create_global::<RoomState, XdgWmBase, ()>(3, ());
    handle.create_global::<RoomState, ZwpLinuxDmabufV1, ()>(3, ());
    handle.create_global::<RoomState, SpatiandXrV1, ()>(5, ());
    while !stop.load(Ordering::Acquire) {
        while let Ok(Some(stream)) = socket.accept() {
            handle.insert_client(stream, Arc::new(Anyone)).unwrap();
        }
        display.dispatch_clients(&mut state).unwrap();
        if state.manner.close.swap(false, Ordering::AcqRel) {
            if let Some(window) = &state.toplevel {
                window.close();
            }
        }
        display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
}

macro_rules! global {
    ($($t:ty),*) => {$(
        impl GlobalDispatch<$t, ()> for RoomState {
            fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, resource: New<$t>, _: &(), init: &mut DataInit<'_, Self>) {
                init.init(resource, ());
            }
        }
    )*};
}
global!(wl_compositor::WlCompositor, XdgWmBase, ZwpLinuxDmabufV1, SpatiandXrV1);

macro_rules! asked {
    ($t:ty, $data:ty, |$state:ident, $object:ident, $request:ident, $kept:ident, $init:ident| $body:expr) => {
        impl Dispatch<$t, $data> for RoomState {
            #[allow(unused_variables)]
            fn request($state: &mut Self, _: &Client, $object: &$t, $request: <$t as Resource>::Request, $kept: &$data, _: &DisplayHandle, $init: &mut DataInit<'_, Self>) {
                $body
            }
        }
    };
}

asked!(wl_compositor::WlCompositor, (), |state, object, request, kept, init| match request {
    wl_compositor::Request::CreateSurface { id } => drop(init.init(id, ())),
    wl_compositor::Request::CreateRegion { id } => drop(init.init(id, ())),
    _ => {}
});
asked!(wl_region::WlRegion, (), |state, object, request, kept, init| {});
asked!(wl_surface::WlSurface, (), |state, object, request, kept, init| match request {
    wl_surface::Request::Attach { buffer, .. } => state.attached = buffer,
    wl_surface::Request::Commit => match state.attached.take() {
        Some(buffer) => {
            let size = *buffer.data::<(i32, i32)>().unwrap();
            state.told.lock().unwrap().pictures.push(size);
            let old = state.shown.replace(buffer);
            if let Some(old) = old.filter(|old| old.is_alive() && !state.manner.keeps_pictures.load(Ordering::Acquire)) {
                old.release();
            }
        }
        None if !state.configured => {
            state.configured = true;
            if let (Some(window), Some(surface)) = (&state.toplevel, &state.surface) {
                window.configure(0, 0, Vec::new());
                surface.configure(1);
            }
        }
        None => {}
    },
    _ => {}
});
asked!(XdgWmBase, (), |state, object, request, kept, init| if let xdg_wm_base::Request::GetXdgSurface { id, .. } = request {
    state.surface = Some(init.init(id, ()));
    state.configured = false;
});
asked!(XdgSurface, (), |state, object, request, kept, init| if let xdg_surface::Request::GetToplevel { id } = request {
    state.toplevel = Some(init.init(id, ()));
});
asked!(XdgToplevel, (), |state, object, request, kept, init| {
    let _: xdg_toplevel::Request = request;
});
asked!(ZwpLinuxDmabufV1, (), |state, object, request, kept, init| if let zwp_linux_dmabuf_v1::Request::CreateParams { params_id } = request {
    init.init(params_id, ());
});
asked!(ZwpLinuxBufferParamsV1, (), |state, object, request, kept, init| if let zwp_linux_buffer_params_v1::Request::CreateImmed { buffer_id, width, height, .. } = request {
    init.init(buffer_id, (width, height));
});
asked!(wl_buffer::WlBuffer, (i32, i32), |state, object, request, kept, init| {});
asked!(wl_seat::WlSeat, (), |state, object, request, kept, init| {});
asked!(wl_pointer::WlPointer, (), |state, object, request, kept, init| {});
asked!(SpatiandXrV1, (), |state, object, request, kept, init| match request {
    spatiand_xr_v1::Request::GetXrSurface { id, .. } => drop(init.init(id, ())),
    spatiand_xr_v1::Request::GetPoseChannel { id } => {
        let channel = init.init(id, ());
        let fd = state.ring.lock().unwrap().read_only().unwrap();
        channel.channel(fd.as_fd(), spatiand_proto::pose::channel_size() as u32);
    }
    _ => {}
});
asked!(SpatiandXrPoseChannelV1, (), |state, object, request, kept, init| {});
asked!(SpatiandXrSurfaceV1, (), |state, object, request, kept, init| if let spatiand_xr_surface_v1::Request::SetFramePose { token, x, y, z, w } = request {
    state.told.lock().unwrap().frame_poses.push((token, [x, y, z, w]));
});

// ---- the game --------------------------------------------------------------------------------

/// An entry point, found as the loader finds it.
pub unsafe fn entry<T: Copy>(instance: xr::Instance, name: &str) -> T {
    let mut found: Option<pfn::VoidFunction> = None;
    let c = CString::new(name).unwrap();
    let said = crate::get_instance_proc_addr(instance, c.as_ptr(), &mut found);
    assert_eq!(said, R::SUCCESS, "{name}");
    let found = found.unwrap();
    assert_eq!(std::mem::size_of::<T>(), std::mem::size_of_val(&found));
    std::mem::transmute_copy(&found)
}

/// An entry point of the runtime, by the specification's name, as a game calls it.
macro_rules! xr_call {
    ($instance:expr, $name:ident ( $($arg:expr),* $(,)? )) => {
        ($crate::rig::entry::<openxr_sys::pfn::$name>($instance, concat!("xr", stringify!($name))))($($arg),*)
    };
}
pub(crate) use xr_call;

pub fn posef() -> xr::Posef {
    crate::pose::Pose::IDENTITY.to_raw()
}

pub fn fill(dst: &mut [std::ffi::c_char], text: &str) {
    dst.fill(0);
    for (slot, byte) in dst.iter_mut().zip(text.bytes()) {
        *slot = byte as _;
    }
}

/// An instance, with the extensions a game asks for.
pub fn instance(minor: u16, extensions: &[&str]) -> xr::Instance {
    let names: Vec<CString> = extensions.iter().map(|e| CString::new(*e).unwrap()).collect();
    let pointers: Vec<*const std::ffi::c_char> = names.iter().map(|n| n.as_ptr()).collect();
    unsafe {
        let mut info: xr::InstanceCreateInfo = std::mem::zeroed();
        info.ty = xr::StructureType::INSTANCE_CREATE_INFO;
        fill(&mut info.application_info.application_name, "a made-up game");
        info.application_info.api_version = xr::Version::new(1, minor, 0);
        info.enabled_extension_count = pointers.len() as u32;
        info.enabled_extension_names = pointers.as_ptr();
        let mut out = xr::Instance::from_raw(0);
        assert_eq!(xr_call!(xr::Instance::from_raw(0), CreateInstance(&info, &mut out)), R::SUCCESS);
        out
    }
}

/// The game's own Vulkan, made through the runtime as `XR_KHR_vulkan_enable2` has it.
pub struct Gpu {
    _entry: ash::Entry,
    pub vk: ash::Instance,
    pub physical: vk::PhysicalDevice,
    pub device: ash::Device,
    pub family: u32,
}

impl Gpu {
    /// `None` where this machine has no Vulkan: the test says so and is not run.
    pub fn open(instance: xr::Instance) -> Option<Gpu> {
        unsafe {
            let entry = ash::Entry::load().map_err(|e| eprintln!("NOT RUN: no Vulkan here: {e}")).ok()?;
            let mut requirements = xr::GraphicsRequirementsVulkanKHR::out(std::ptr::null_mut()).assume_init();
            assert_eq!(xr_call!(instance, GetVulkanGraphicsRequirements2KHR(instance, xr::SystemId::from_raw(1), &mut requirements)), R::SUCCESS);
            let app = vk::ApplicationInfo::default().api_version(vk::make_api_version(0, 1, 1, 0));
            let vk_info = vk::InstanceCreateInfo::default().application_info(&app);
            // A loader with no driver behind it (a build machine with no graphics card) makes not even a
            // plain instance: what the runtime would hand back is Vulkan's own refusal, not a fault of its.
            match entry.create_instance(&vk_info, None) {
                Ok(plain) => plain.destroy_instance(None),
                Err(e) => {
                    eprintln!("NOT RUN: Vulkan makes no instance here: {e}");
                    return None;
                }
            }
            let mut info: xr::VulkanInstanceCreateInfoKHR = std::mem::zeroed();
            info.ty = xr::StructureType::VULKAN_INSTANCE_CREATE_INFO_KHR;
            info.pfn_get_instance_proc_addr = Some(std::mem::transmute(entry.static_fn().get_instance_proc_addr));
            info.vulkan_create_info = &vk_info as *const _ as *const _;
            let (mut raw, mut result) = (std::ptr::null(), 0);
            let made = xr_call!(instance, CreateVulkanInstanceKHR(instance, &info, &mut raw, &mut result));
            assert_eq!(made, R::SUCCESS, "Vulkan's own answer was {result}");
            let vk = ash::Instance::load(entry.static_fn(), vk::Instance::from_raw(raw as u64));
            if vk.enumerate_physical_devices().map_or(true, |d| d.is_empty()) {
                eprintln!("NOT RUN: Vulkan has no device here");
                return None;
            }
            let mut get: xr::VulkanGraphicsDeviceGetInfoKHR = std::mem::zeroed();
            get.ty = xr::StructureType::VULKAN_GRAPHICS_DEVICE_GET_INFO_KHR;
            get.vulkan_instance = raw;
            let mut physical = std::ptr::null();
            assert_eq!(xr_call!(instance, GetVulkanGraphicsDevice2KHR(instance, &get, &mut physical)), R::SUCCESS);
            let physical_vk = vk::PhysicalDevice::from_raw(physical as u64);
            let family = vk
                .get_physical_device_queue_family_properties(physical_vk)
                .iter()
                .position(|f| f.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                .unwrap() as u32;
            let priorities = [1.0f32];
            let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
            let device_info = vk::DeviceCreateInfo::default().queue_create_infos(&queues);
            let mut info: xr::VulkanDeviceCreateInfoKHR = std::mem::zeroed();
            info.ty = xr::StructureType::VULKAN_DEVICE_CREATE_INFO_KHR;
            info.pfn_get_instance_proc_addr = Some(std::mem::transmute(entry.static_fn().get_instance_proc_addr));
            info.vulkan_physical_device = physical;
            info.vulkan_create_info = &device_info as *const _ as *const _;
            let mut device = std::ptr::null();
            assert_eq!(xr_call!(instance, CreateVulkanDeviceKHR(instance, &info, &mut device, &mut result)), R::SUCCESS);
            let device = ash::Device::load(vk.fp_v1_0(), vk::Device::from_raw(device as u64));
            Some(Gpu { _entry: entry, vk, physical: physical_vk, device, family })
        }
    }

    /// `xrCreateSession`.
    pub fn session(&self, instance: xr::Instance) -> xr::Session {
        unsafe {
            let mut binding: xr::GraphicsBindingVulkanKHR = std::mem::zeroed();
            binding.ty = xr::StructureType::GRAPHICS_BINDING_VULKAN_KHR;
            binding.instance = self.vk.handle().as_raw() as usize as *const _;
            binding.physical_device = self.physical.as_raw() as usize as *const _;
            binding.device = self.device.handle().as_raw() as usize as *const _;
            binding.queue_family_index = self.family;
            let mut info: xr::SessionCreateInfo = std::mem::zeroed();
            info.ty = xr::StructureType::SESSION_CREATE_INFO;
            info.next = &binding as *const _ as *const _;
            info.system_id = xr::SystemId::from_raw(1);
            let mut session = xr::Session::from_raw(0);
            assert_eq!(xr_call!(instance, CreateSession(instance, &info, &mut session)), R::SUCCESS);
            session
        }
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_device(None);
            self.vk.destroy_instance(None);
        }
    }
}

/// An OpenGL context of no window, current on this thread: what a game that draws with OpenGL has.
pub struct Gl {
    display: *const std::ffi::c_void,
    context: *const std::ffi::c_void,
    function: unsafe extern "C" fn(*const std::ffi::c_char) -> *const std::ffi::c_void,
}

impl Gl {
    /// `None` where this machine has no such OpenGL: the test says so and is not run.
    pub fn open() -> Option<Gl> {
        use std::ffi::{c_char, c_void};
        const SURFACELESS: u32 = 0x31DD;
        const OPENGL: u32 = 0x30A2;
        unsafe {
            let egl = libc::dlopen(c"libEGL.so.1".as_ptr(), libc::RTLD_NOW);
            if egl.is_null() {
                eprintln!("NOT RUN: no EGL here");
                return None;
            }
            macro_rules! egl {
                ($name:literal, $t:ty) => {
                    std::mem::transmute::<*mut c_void, $t>(libc::dlsym(egl, $name.as_ptr()))
                };
            }
            let function = egl!(c"eglGetProcAddress", unsafe extern "C" fn(*const c_char) -> *const c_void);
            let display = egl!(c"eglGetPlatformDisplay", unsafe extern "C" fn(u32, *const c_void, *const isize) -> *const c_void)(SURFACELESS, std::ptr::null(), std::ptr::null());
            egl!(c"eglInitialize", unsafe extern "C" fn(*const c_void, *mut i32, *mut i32) -> u32)(display, std::ptr::null_mut(), std::ptr::null_mut());
            egl!(c"eglBindAPI", unsafe extern "C" fn(u32) -> u32)(OPENGL);
            let wanted = [0x3098, 4, 0x30FB, 5, 0x3038];
            let context = egl!(c"eglCreateContext", unsafe extern "C" fn(*const c_void, *const c_void, *const c_void, *const i32) -> *const c_void)(display, std::ptr::null(), std::ptr::null(), wanted.as_ptr());
            if context.is_null() {
                eprintln!("NOT RUN: no OpenGL 4.5 without a window here");
                return None;
            }
            let gl = Gl { display, context, function };
            assert!(gl.current(true));
            Some(gl)
        }
    }

    pub fn current(&self, on: bool) -> bool {
        unsafe {
            let make: unsafe extern "C" fn(*const std::ffi::c_void, *const std::ffi::c_void, *const std::ffi::c_void, *const std::ffi::c_void) -> u32 = self.gl("eglMakeCurrent");
            make(self.display, std::ptr::null(), std::ptr::null(), if on { self.context } else { std::ptr::null() }) == 1
        }
    }

    pub unsafe fn gl<T: Copy>(&self, name: &str) -> T {
        let name = CString::new(name).unwrap();
        let found = (self.function)(name.as_ptr());
        assert!(!found.is_null(), "{name:?}");
        std::mem::transmute_copy(&found)
    }

    /// `xrCreateSession`; what it said, where there is none.
    pub fn session(&self, instance: xr::Instance) -> Result<xr::Session, R> {
        unsafe {
            let mut requirements = xr::GraphicsRequirementsOpenGLKHR::out(std::ptr::null_mut()).assume_init();
            assert_eq!(xr_call!(instance, GetOpenGLGraphicsRequirementsKHR(instance, xr::SystemId::from_raw(1), &mut requirements)), R::SUCCESS);
            let mut binding: xr::GraphicsBindingOpenGLWaylandKHR = std::mem::zeroed();
            binding.ty = xr::StructureType::GRAPHICS_BINDING_OPENGL_WAYLAND_KHR;
            let mut info: xr::SessionCreateInfo = std::mem::zeroed();
            info.ty = xr::StructureType::SESSION_CREATE_INFO;
            info.next = &binding as *const _ as *const _;
            info.system_id = xr::SystemId::from_raw(1);
            let mut session = xr::Session::from_raw(0);
            match xr_call!(instance, CreateSession(instance, &info, &mut session)) {
                R::SUCCESS => Ok(session),
                said => Err(said),
            }
        }
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        self.current(false);
    }
}

/// A session with neither a graphics API nor a room, for what needs neither.
pub fn bare_session(instance: xr::Instance) -> xr::Session {
    use crate::object::*;
    let handle = new_handle();
    let session = Arc::new(Session {
        handle,
        instance: INSTANCES.get(instance.into_raw()).unwrap(),
        vk: None,
        gl: None,
        link: None,
        run: Mutex::new(SessionRun {
            state: SessionState::Idle,
            begun: false,
            frame_open: false,
            waits: 0,
            last_index: 0,
            next_frame_ns: 0,
            last_predicted_ns: 0,
            frame_period_ns: 2_000_000,
            local_origin: None,
            warned_layers: false,
            quads: Vec::new(),
            frames: 0,
        }),
        output: Mutex::new(None),
        input: Mutex::new(InputState::default()),
    });
    session.input.lock().unwrap().tried = true;
    SESSIONS.insert(handle, session.clone());
    session.push_state(SessionState::Idle);
    session.push_state(SessionState::Ready);
    xr::Session::from_raw(handle)
}

pub fn swapchain_info(format: vk::Format, width: u32, height: u32) -> xr::SwapchainCreateInfo {
    xr::SwapchainCreateInfo {
        ty: xr::StructureType::SWAPCHAIN_CREATE_INFO,
        next: std::ptr::null(),
        create_flags: xr::SwapchainCreateFlags::EMPTY,
        usage_flags: xr::SwapchainUsageFlags::COLOR_ATTACHMENT | xr::SwapchainUsageFlags::SAMPLED,
        format: format.as_raw() as i64,
        sample_count: 1,
        width,
        height,
        face_count: 1,
        array_size: 1,
        mip_count: 1,
    }
}

/// A session begun, with a swapchain for both eyes and a space: a game in its frame loop.
pub struct Game {
    pub instance: xr::Instance,
    pub session: xr::Session,
    pub swapchain: xr::Swapchain,
    pub space: xr::Space,
    pub size: (u32, u32),
}

impl Game {
    pub fn begin(instance: xr::Instance, session: xr::Session, size: (u32, u32)) -> Game {
        let mut game = Game::begin_with(instance, session, size);
        game.new_swapchain(size);
        game
    }

    fn begin_with(instance: xr::Instance, session: xr::Session, size: (u32, u32)) -> Game {
        unsafe {
            let begin = xr::SessionBeginInfo {
                ty: xr::StructureType::SESSION_BEGIN_INFO,
                next: std::ptr::null(),
                primary_view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
            };
            assert_eq!(xr_call!(instance, BeginSession(session, &begin)), R::SUCCESS);
            Game { instance, session, swapchain: xr::Swapchain::from_raw(0), space: local_space(instance, session), size }
        }
    }

    /// The same for a game that draws with OpenGL.
    pub fn begin_gl(instance: xr::Instance, session: xr::Session, size: (u32, u32)) -> Game {
        let mut game = Game::begin_with(instance, session, size);
        let mut info = swapchain_info(vk::Format::UNDEFINED, size.0, size.1);
        info.format = crate::gl::SRGB8_ALPHA8 as i64;
        unsafe { assert_eq!(xr_call!(instance, CreateSwapchain(session, &info, &mut game.swapchain)), R::SUCCESS) };
        game
    }

    pub fn new_swapchain(&mut self, size: (u32, u32)) {
        let info = swapchain_info(vk::Format::R8G8B8A8_SRGB, size.0, size.1);
        self.size = size;
        unsafe { assert_eq!(xr_call!(self.instance, CreateSwapchain(self.session, &info, &mut self.swapchain)), R::SUCCESS) };
    }

    /// The game's next picture: an image taken, waited for and given back.
    pub fn draw(&self) {
        unsafe {
            let mut index = 0;
            assert_eq!(xr_call!(self.instance, AcquireSwapchainImage(self.swapchain, std::ptr::null(), &mut index)), R::SUCCESS);
            let wait = xr::SwapchainImageWaitInfo { ty: xr::StructureType::SWAPCHAIN_IMAGE_WAIT_INFO, next: std::ptr::null(), timeout: xr::Duration::INFINITE };
            assert_eq!(xr_call!(self.instance, WaitSwapchainImage(self.swapchain, &wait)), R::SUCCESS);
            assert_eq!(xr_call!(self.instance, ReleaseSwapchainImage(self.swapchain, std::ptr::null())), R::SUCCESS);
        }
    }

    /// Whether this machine's Vulkan can show a room a picture at all: draws the first, and where its
    /// memory cannot be handed to another process the test says so and is not run.
    pub fn shows(&self) -> bool {
        self.draw();
        let shown = self.frame().0 == R::SUCCESS;
        if !shown {
            eprintln!("NOT RUN: this Vulkan has no memory another process can be shown");
        }
        shown
    }

    /// One turn of the frame loop, with the picture in it; what `xrEndFrame` said, and for when
    /// the frame was.
    pub fn frame(&self) -> (R, i64) {
        unsafe {
            let mut state: xr::FrameState = std::mem::zeroed();
            state.ty = xr::StructureType::FRAME_STATE;
            assert_eq!(xr_call!(self.instance, WaitFrame(self.session, std::ptr::null(), &mut state)), R::SUCCESS);
            let begun = xr_call!(self.instance, BeginFrame(self.session, std::ptr::null()));
            assert!(begun == R::SUCCESS || begun == R::FRAME_DISCARDED, "{begun:?}");
            let mut views: [xr::CompositionLayerProjectionView; 2] = std::mem::zeroed();
            for view in &mut views {
                view.ty = xr::StructureType::COMPOSITION_LAYER_PROJECTION_VIEW;
                view.pose = posef();
                view.fov = xr::Fovf { angle_left: -0.4, angle_right: 0.4, angle_up: 0.2, angle_down: -0.2 };
                view.sub_image.swapchain = self.swapchain;
                view.sub_image.image_rect.extent = xr::Extent2Di { width: self.size.0 as i32, height: self.size.1 as i32 };
            }
            let mut layer: xr::CompositionLayerProjection = std::mem::zeroed();
            layer.ty = xr::StructureType::COMPOSITION_LAYER_PROJECTION;
            layer.space = self.space;
            layer.view_count = 2;
            layer.views = views.as_ptr();
            let layers = [&layer as *const _ as *const xr::CompositionLayerBaseHeader];
            let end = xr::FrameEndInfo {
                ty: xr::StructureType::FRAME_END_INFO,
                next: std::ptr::null(),
                display_time: state.predicted_display_time,
                environment_blend_mode: xr::EnvironmentBlendMode::OPAQUE,
                layer_count: 1,
                layers: layers.as_ptr(),
            };
            (xr_call!(self.instance, EndFrame(self.session, &end)), state.predicted_display_time.as_nanos())
        }
    }
}

pub fn local_space(instance: xr::Instance, session: xr::Session) -> xr::Space {
    space(instance, session, xr::ReferenceSpaceType::LOCAL)
}

pub fn space(instance: xr::Instance, session: xr::Session, kind: xr::ReferenceSpaceType) -> xr::Space {
    let info = xr::ReferenceSpaceCreateInfo {
        ty: xr::StructureType::REFERENCE_SPACE_CREATE_INFO,
        next: std::ptr::null(),
        reference_space_type: kind,
        pose_in_reference_space: posef(),
    };
    let mut space = xr::Space::from_raw(0);
    unsafe { assert_eq!(xr_call!(instance, CreateReferenceSpace(session, &info, &mut space)), R::SUCCESS) };
    space
}

/// The states a game is told of, in order, emptying the queue.
pub fn states(instance: xr::Instance) -> Vec<xr::SessionState> {
    let mut said = Vec::new();
    unsafe {
        loop {
            let mut event: xr::EventDataBuffer = std::mem::zeroed();
            event.ty = xr::StructureType::EVENT_DATA_BUFFER;
            match xr_call!(instance, PollEvent(instance, &mut event)) {
                R::EVENT_UNAVAILABLE => return said,
                other => assert_eq!(other, R::SUCCESS),
            }
            if event.ty == xr::StructureType::EVENT_DATA_SESSION_STATE_CHANGED {
                said.push((*(&event as *const _ as *const xr::EventDataSessionStateChanged)).state);
            }
        }
    }
}
