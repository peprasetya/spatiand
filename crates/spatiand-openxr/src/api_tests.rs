//! The entry points as a game calls them, against the made-up room and game of `rig`.

use std::sync::Arc;
use std::time::Duration;

use ash::vk;
use openxr_sys::{self as xr, Handle, Result as R};

use crate::object::*;
use crate::rig::*;

const VULKAN: &[&str] = &["XR_KHR_vulkan_enable2"];

/// A session and an instance destroyed take with them what was made in them, as the
/// specification has a parent's children go: a game may leave its swapchains to that, and their
/// pictures stayed in the GPU's memory, one set more for each session a game had had.
#[test]
fn what_was_made_in_a_session_goes_with_it() {
    let _none = no_room();
    let instance = instance(0, VULKAN);
    let Some(gpu) = Gpu::open(instance) else { return };
    unsafe {
        let session = gpu.session(instance);
        let game = Game::begin(instance, session, (640, 360));
        game.draw();
        let swapchain = SWAPCHAINS.get(game.swapchain.into_raw()).unwrap();
        let (left, right) = (SESSIONS.get(session.into_raw()).unwrap(), Arc::downgrade(&swapchain));
        let images = left.vk.as_ref().unwrap().alive.clone();
        drop((left, swapchain));
        assert_eq!(images.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert_eq!(xr_call!(instance, DestroySession(session)), R::SUCCESS);
        assert_eq!(images.load(std::sync::atomic::Ordering::SeqCst), 0, "its pictures are still in the GPU's memory");
        assert!(right.upgrade().is_none(), "the swapchain is still kept");
        assert_eq!(xr_call!(instance, DestroySwapchain(game.swapchain)), R::ERROR_HANDLE_INVALID);
        assert_eq!(xr_call!(instance, DestroySpace(game.space)), R::ERROR_HANDLE_INVALID);
        // And an instance's: its session, that one's, and its actions.
        let session = gpu.session(instance);
        let game = Game::begin(instance, session, (640, 360));
        let set = action_set(instance, "play");
        let action = action(instance, set, "jump", xr::ActionType::BOOLEAN_INPUT);
        assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS);
        assert!(SWAPCHAINS.get(game.swapchain.into_raw()).is_none() && SPACES.get(game.space.into_raw()).is_none());
        assert!(ACTION_SETS.get(set.into_raw()).is_none() && ACTIONS.get(action.into_raw()).is_none());
    }
}

/// `xrDestroySession` returns when the session is gone, not when it is no longer in the table: a
/// thread asking for events holds each session a moment, and the last to let go is the one that
/// waits for the game's Vulkan device and gives back what was made in it -- a device the game
/// destroys as soon as `xrDestroySession` has returned.
#[test]
fn a_session_is_gone_when_its_destroying_returns() {
    let instance = instance(0, &[]);
    let session = bare_session(instance);
    let weak = Arc::downgrade(&SESSIONS.get(session.into_raw()).unwrap());
    let asking = SESSIONS.all();
    let poll = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        drop(asking);
    });
    unsafe { assert_eq!(xr_call!(instance, DestroySession(session)), R::SUCCESS) };
    assert_eq!(weak.strong_count(), 0, "still there, for another thread to take apart later");
    poll.join().unwrap();
}

/// The room going away before a game's first picture, or as it changes the size of its pictures:
/// every `xrEndFrame` failed, which a game takes for the end of it, and left a frame in the GPU's
/// memory each time. The game is told by its session's states, and until it acts on them its
/// frames go nowhere.
#[test]
fn a_room_that_goes_costs_a_game_neither_its_frames_nor_its_memory() {
    let mut room = Room::open();
    let instance = instance(0, VULKAN);
    let Some(gpu) = Gpu::open(instance) else { return };
    room.head(0.0);
    let session = gpu.session(instance);
    let mut game = Game::begin(instance, session, (640, 360));
    if !game.shows() {
        return;
    }
    assert_eq!(states(instance), [xr::SessionState::IDLE, xr::SessionState::READY, xr::SessionState::SYNCHRONIZED]);
    let images = SESSIONS.get(session.into_raw()).unwrap().vk.as_ref().unwrap().alive.clone();
    let alive = || images.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(alive(), 6, "the game's three and the room's three");
    room.gone();
    assert!(until(|| SESSIONS.get(session.into_raw()).unwrap().link.as_ref().unwrap().is_closed()));
    game.new_swapchain((800, 450));
    game.draw();
    let before = alive();
    for n in 0..10 {
        assert_eq!(game.frame().0, R::SUCCESS, "frame {n}");
    }
    assert!(alive() <= before, "{before} pictures in the GPU's memory became {}", alive());
    assert_eq!(states(instance).last(), Some(&xr::SessionState::STOPPING));
    unsafe { assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS) };
}

/// LOCAL space begins where the head is when a game starts, and is that for good. A room hands
/// over its pose channel before the first pose is in it -- a host does until its headset sends
/// one -- and a game that asked for a place then had LOCAL fixed facing the room's own way,
/// wherever the buddy was turned.
#[test]
fn local_space_waits_for_a_head() {
    let room = Room::open();
    let instance = instance(0, VULKAN);
    let Some(gpu) = Gpu::open(instance) else { return };
    let session = gpu.session(instance);
    let (view, local) = (space(instance, session, xr::ReferenceSpaceType::VIEW), local_space(instance, session));
    let ahead = || unsafe {
        let mut at: xr::SpaceLocation = std::mem::zeroed();
        at.ty = xr::StructureType::SPACE_LOCATION;
        assert_eq!(xr_call!(instance, LocateSpace(view, local, xr::Time::from_nanos(crate::time::now_ns()), &mut at)), R::SUCCESS);
        crate::pose::Pose::from_raw(&at.pose).orientation * glam::Vec3::NEG_Z
    };
    // Asked before there is a pose, as a game lays out its spaces before its first frame.
    ahead();
    room.head(1.5);
    let turned = ahead();
    assert!(turned.dot(glam::Vec3::NEG_Z) > 0.99, "the buddy looks {turned} in LOCAL as the game starts");
    room.head(2.0);
    let turned = ahead();
    assert!((turned.dot(glam::Vec3::NEG_Z) - 0.5f32.cos()).abs() < 0.01, "and it stays there: {turned}");
    unsafe { assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS) };
}

/// Asked to stop twice -- by its own menu's Quit on two frames running, or by the room's closing
/// the window as the game quits -- a session is told STOPPING once. The second one had a game end
/// its session twice, and the refusal of the second is an error a game may end on.
#[test]
fn a_session_stops_once() {
    let instance = instance(0, &[]);
    let session = bare_session(instance);
    unsafe {
        let begin = xr::SessionBeginInfo {
            ty: xr::StructureType::SESSION_BEGIN_INFO,
            next: std::ptr::null(),
            primary_view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
        };
        assert_eq!(xr_call!(instance, BeginSession(session, &begin)), R::SUCCESS);
        states(instance);
        assert_eq!(xr_call!(instance, RequestExitSession(session)), R::SUCCESS);
        assert_eq!(xr_call!(instance, RequestExitSession(session)), R::SUCCESS);
        assert_eq!(states(instance), [xr::SessionState::SYNCHRONIZED, xr::SessionState::STOPPING]);
        assert_eq!(xr_call!(instance, EndSession(session)), R::SUCCESS);
        assert_eq!(states(instance), [xr::SessionState::IDLE, xr::SessionState::EXITING]);
        assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS);
    }
}

fn action_set(instance: xr::Instance, name: &str) -> xr::ActionSet {
    unsafe {
        let mut info: xr::ActionSetCreateInfo = std::mem::zeroed();
        info.ty = xr::StructureType::ACTION_SET_CREATE_INFO;
        fill(&mut info.action_set_name, name);
        fill(&mut info.localized_action_set_name, name);
        let mut set = xr::ActionSet::from_raw(0);
        assert_eq!(xr_call!(instance, CreateActionSet(instance, &info, &mut set)), R::SUCCESS);
        set
    }
}

fn action(instance: xr::Instance, set: xr::ActionSet, name: &str, kind: xr::ActionType) -> xr::Action {
    unsafe {
        let mut info: xr::ActionCreateInfo = std::mem::zeroed();
        info.ty = xr::StructureType::ACTION_CREATE_INFO;
        fill(&mut info.action_name, name);
        fill(&mut info.localized_action_name, name);
        info.action_type = kind;
        let mut action = xr::Action::from_raw(0);
        assert_eq!(xr_call!(instance, CreateAction(set, &info, &mut action)), R::SUCCESS);
        action
    }
}

fn path(instance: xr::Instance, text: &str) -> xr::Path {
    let text = std::ffi::CString::new(text).unwrap();
    let mut path = xr::Path::from_raw(0);
    unsafe { assert_eq!(xr_call!(instance, StringToPath(instance, text.as_ptr(), &mut path)), R::SUCCESS) };
    path
}

fn suggest(instance: xr::Instance, profile: &str, bindings: &[(xr::Action, &str)]) {
    let list: Vec<xr::ActionSuggestedBinding> =
        bindings.iter().map(|(action, to)| xr::ActionSuggestedBinding { action: *action, binding: path(instance, to) }).collect();
    let info = xr::InteractionProfileSuggestedBinding {
        ty: xr::StructureType::INTERACTION_PROFILE_SUGGESTED_BINDING,
        next: std::ptr::null(),
        interaction_profile: path(instance, profile),
        count_suggested_bindings: list.len() as u32,
        suggested_bindings: list.as_ptr(),
    };
    unsafe { assert_eq!(xr_call!(instance, SuggestInteractionProfileBindings(instance, &info)), R::SUCCESS) };
}

fn sync(instance: xr::Instance, session: xr::Session, sets: &[xr::ActionSet]) -> R {
    let active: Vec<xr::ActiveActionSet> = sets.iter().map(|s| xr::ActiveActionSet { action_set: *s, subaction_path: xr::Path::NULL }).collect();
    let info = xr::ActionsSyncInfo {
        ty: xr::StructureType::ACTIONS_SYNC_INFO,
        next: std::ptr::null(),
        count_active_action_sets: active.len() as u32,
        active_action_sets: if active.is_empty() { std::ptr::null() } else { active.as_ptr() },
    };
    unsafe { xr_call!(instance, SyncActions(session, &info)) }
}

fn state_info(action: xr::Action) -> xr::ActionStateGetInfo {
    xr::ActionStateGetInfo { ty: xr::StructureType::ACTION_STATE_GET_INFO, next: std::ptr::null(), action, subaction_path: xr::Path::NULL }
}

/// Whether it is active, on, and changed since the last sync.
fn boolean(instance: xr::Instance, session: xr::Session, action: xr::Action) -> (bool, bool, bool) {
    unsafe {
        let mut state: xr::ActionStateBoolean = std::mem::zeroed();
        state.ty = xr::StructureType::ACTION_STATE_BOOLEAN;
        assert_eq!(xr_call!(instance, GetActionStateBoolean(session, &state_info(action), &mut state)), R::SUCCESS);
        (state.is_active.into(), state.current_state.into(), state.changed_since_last_sync.into())
    }
}

/// A session with the focus, and `press` to do as the buddy does on the pad.
fn playing(instance: xr::Instance, sets: &[xr::ActionSet]) -> xr::Session {
    let session = bare_session(instance);
    let info = xr::SessionActionSetsAttachInfo {
        ty: xr::StructureType::SESSION_ACTION_SETS_ATTACH_INFO,
        next: std::ptr::null(),
        count_action_sets: sets.len() as u32,
        action_sets: sets.as_ptr(),
    };
    unsafe { assert_eq!(xr_call!(instance, AttachSessionActionSets(session, &info)), R::SUCCESS) };
    let s = SESSIONS.get(session.into_raw()).unwrap();
    s.push_state(SessionState::Focused);
    s.input.lock().unwrap().has_pointer = true;
    session
}

fn pad(session: xr::Session, change: impl FnOnce(&mut crate::input::PadState)) {
    change(&mut SESSIONS.get(session.into_raw()).unwrap().input.lock().unwrap().state);
}

fn press(pad: &mut crate::input::PadState, button: u16) {
    pad.down.insert(button);
}

const TOUCH: &str = "/interaction_profiles/oculus/touch_controller";
const BUTTON_A: u16 = 0x130;

/// A press is a change once: at the sync that brought it. For 50 ms every sync said it was, which
/// at a game's frame rate is several, and "changed and down" is how a game sees a press: one
/// press of a menu's button was four.
#[test]
fn a_press_is_a_change_at_one_sync() {
    let instance = instance(0, &[]);
    let set = action_set(instance, "play");
    let jump = action(instance, set, "jump", xr::ActionType::BOOLEAN_INPUT);
    let fire = action(instance, set, "fire", xr::ActionType::BOOLEAN_INPUT);
    suggest(instance, TOUCH, &[(jump, "/user/hand/right/input/a/click"), (fire, "/user/hand/right/input/trigger/value")]);
    let session = playing(instance, &[set]);
    let turn = || assert_eq!(sync(instance, session, &[set]), R::SUCCESS);
    let said = |action| boolean(instance, session, action);
    turn();
    assert_eq!(said(jump), (true, false, false), "at rest, nothing has changed");
    pad(session, |p| press(p, BUTTON_A));
    turn();
    assert_eq!(said(jump), (true, true, true));
    assert_eq!(said(jump), (true, true, true), "asked twice in a frame, told the same");
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(5));
        turn();
        assert_eq!(said(jump), (true, true, false), "still down is no new press");
    }
    pad(session, |p| p.down.clear());
    turn();
    assert_eq!(said(jump), (true, false, true));
    // A trigger read as a button: a finger moving on it is no press either.
    for (pulled, want) in [(0.9, (true, true, true)), (0.8, (true, true, false)), (0.95, (true, true, false)), (0.2, (true, false, true)), (0.1, (true, false, false))] {
        pad(session, |p| p.triggers[1] = pulled);
        turn();
        assert_eq!(said(fire), want, "pulled to {pulled}");
    }
    unsafe { assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS) };
}

/// Only the sets a sync names are played with: a game with a menu open syncs its menu's set and
/// not its player's, and the stick that moved through the menu moved the player behind it too.
#[test]
fn an_action_of_a_set_not_synced_is_not_active() {
    let instance = instance(0, &[]);
    let (play, menu) = (action_set(instance, "play"), action_set(instance, "menu"));
    let jump = action(instance, play, "jump", xr::ActionType::BOOLEAN_INPUT);
    let choose = action(instance, menu, "choose", xr::ActionType::BOOLEAN_INPUT);
    suggest(instance, TOUCH, &[(jump, "/user/hand/right/input/a/click"), (choose, "/user/hand/right/input/a/click")]);
    let session = playing(instance, &[play, menu]);
    pad(session, |p| press(p, BUTTON_A));
    let said = |action| boolean(instance, session, action);
    assert_eq!(said(jump), (false, false, false), "nothing is, before the first sync");
    assert_eq!(sync(instance, session, &[play]), R::SUCCESS);
    assert_eq!((said(jump).0, said(choose)), (true, (false, false, false)));
    assert_eq!(sync(instance, session, &[menu]), R::SUCCESS);
    assert_eq!((said(jump), said(choose).0), ((false, false, false), true));
    assert_eq!(sync(instance, session, &[]), R::SUCCESS);
    assert_eq!((said(jump), said(choose)), ((false, false, false), (false, false, false)));
    unsafe { assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS) };
}

/// A binding may name an input and leave the runtime to take the part of it that suits the
/// action: `.../input/a` for a button, `.../input/trigger` for how far it is pulled. Such paths
/// were taken as good and then read as nothing, or as all or nothing.
#[test]
fn an_input_named_whole_gives_the_part_an_action_wants() {
    let instance = instance(1, &[]);
    let set = action_set(instance, "play");
    let jump = action(instance, set, "jump", xr::ActionType::BOOLEAN_INPUT);
    let pull = action(instance, set, "pull", xr::ActionType::FLOAT_INPUT);
    let step = action(instance, set, "step", xr::ActionType::BOOLEAN_INPUT);
    suggest(
        instance,
        TOUCH,
        &[(jump, "/user/hand/right/input/a"), (pull, "/user/hand/right/input/trigger"), (step, "/user/hand/left/input/thumbstick")],
    );
    let session = playing(instance, &[set]);
    pad(session, |p| {
        p.down.insert(BUTTON_A);
        p.triggers[1] = 0.3;
        p.sticks[1] = 1.0;
    });
    assert_eq!(sync(instance, session, &[set]), R::SUCCESS);
    assert_eq!(boolean(instance, session, jump), (true, true, true));
    unsafe {
        let mut state: xr::ActionStateFloat = std::mem::zeroed();
        state.ty = xr::StructureType::ACTION_STATE_FLOAT;
        assert_eq!(xr_call!(instance, GetActionStateFloat(session, &state_info(pull), &mut state)), R::SUCCESS);
        assert_eq!((bool::from(state.is_active), state.current_state), (true, 0.3), "a trigger pulled a third of the way");
    }
    assert_eq!(boolean(instance, session, step), (true, false, false), "a stick pushed is not a stick clicked");
    unsafe { assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS) };
}

/// A velocity asked for with a place is answered -- that none is known -- and not left as the
/// game's memory had it.
#[test]
fn a_velocity_asked_for_is_answered() {
    let instance = instance(0, &[]);
    let session = bare_session(instance);
    let (view, local) = (space(instance, session, xr::ReferenceSpaceType::VIEW), local_space(instance, session));
    unsafe {
        let mut velocity: xr::SpaceVelocity = std::mem::zeroed();
        velocity.ty = xr::StructureType::SPACE_VELOCITY;
        velocity.velocity_flags = xr::SpaceVelocityFlags::from_raw(0xabcd_ef03);
        velocity.linear_velocity.x = 1e9;
        let mut at: xr::SpaceLocation = std::mem::zeroed();
        at.ty = xr::StructureType::SPACE_LOCATION;
        at.next = &mut velocity as *mut _ as *mut _;
        assert_eq!(xr_call!(instance, LocateSpace(view, local, xr::Time::from_nanos(5), &mut at)), R::SUCCESS);
        assert_eq!((velocity.velocity_flags.into_raw(), velocity.linear_velocity.x), (0, 0.0));
        assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS);
    }
}

/// What `call` says in a copy of this process, or the signal that ended the copy: a runtime that
/// falls over takes the game with it, and would take the test.
fn apart(call: impl FnOnce() -> R) -> Result<R, i32> {
    unsafe {
        let mut pipe = [0; 2];
        assert_eq!(libc::pipe(pipe.as_mut_ptr()), 0);
        let child = libc::fork();
        assert!(child >= 0);
        if child == 0 {
            // A loop without an end is ended.
            libc::alarm(3);
            let said = call().into_raw();
            libc::write(pipe[1], &said as *const i32 as *const _, 4);
            libc::_exit(0);
        }
        let mut status = 0;
        libc::waitpid(child, &mut status, 0);
        libc::close(pipe[1]);
        let mut said = 0i32;
        let read = libc::read(pipe[0], &mut said as *mut i32 as *mut _, 4);
        libc::close(pipe[0]);
        if read == 4 { Ok(R::from_raw(said)) } else { Err(libc::WTERMSIG(status)) }
    }
}

/// What a game hands in wrongly is refused, and does not end the game: a pointer to nothing where
/// something is needed, a chain of structures without an end, a count past what may be.
#[test]
fn what_is_handed_in_wrongly_is_refused() {
    use std::ptr::{null, null_mut};
    let _none = no_room();
    let i = instance(1, &["XR_KHR_vulkan_enable", "XR_KHR_vulkan_enable2", "XR_KHR_opengl_enable", "XR_KHR_convert_timespec_time"]);
    let s = bare_session(i);
    let set = action_set(i, "play");
    let jump = action(i, set, "jump", xr::ActionType::BOOLEAN_INPUT);
    let at = space(i, s, xr::ReferenceSpaceType::LOCAL);
    let system = xr::SystemId::from_raw(1);
    let stereo = xr::ViewConfigurationType::PRIMARY_STEREO;
    let now = xr::Time::from_nanos(1000);
    let some = path(i, "/user/hand/left");
    let mut wrong: Vec<String> = Vec::new();
    macro_rules! refused {
        ($name:ident ( $($arg:expr),* $(,)? )) => {
            let said = apart(|| unsafe { xr_call!(i, $name($($arg),*)) });
            match said {
                Ok(R::ERROR_VALIDATION_FAILURE) => {}
                other => wrong.push(format!("xr{}({}): {other:?}", stringify!($name), stringify!($($arg),*))),
            }
        };
    }
    refused!(CreateInstance(null(), null_mut()));
    refused!(EnumerateInstanceExtensionProperties(null(), 100, &mut 0, null_mut()));
    refused!(GetInstanceProperties(i, null_mut()));
    refused!(PollEvent(i, null_mut()));
    refused!(ResultToString(i, R::SUCCESS, null_mut()));
    refused!(StructureTypeToString(i, xr::StructureType::EVENT_DATA_BUFFER, null_mut()));
    refused!(StringToPath(i, null(), &mut { some }));
    refused!(StringToPath(i, c"/user".as_ptr(), null_mut()));
    refused!(PathToString(i, some, 0, null_mut(), null_mut()));
    refused!(PathToString(i, some, 100, &mut 0, null_mut()));
    refused!(GetSystem(i, null(), null_mut()));
    refused!(GetSystemProperties(i, system, null_mut()));
    refused!(EnumerateEnvironmentBlendModes(i, system, stereo, 5, &mut 0, null_mut()));
    refused!(GetViewConfigurationProperties(i, system, stereo, null_mut()));
    refused!(EnumerateViewConfigurationViews(i, system, stereo, 0, null_mut(), null_mut()));
    refused!(EnumerateViewConfigurationViews(i, system, stereo, 2, &mut 0, null_mut()));
    refused!(GetVulkanGraphicsRequirements2KHR(i, system, null_mut()));
    refused!(GetOpenGLGraphicsRequirementsKHR(i, system, null_mut()));
    refused!(CreateVulkanInstanceKHR(i, null(), null_mut(), null_mut()));
    refused!(GetVulkanGraphicsDevice2KHR(i, null(), null_mut()));
    refused!(GetVulkanInstanceExtensionsKHR(i, system, 0, null_mut(), null_mut()));
    refused!(GetVulkanDeviceExtensionsKHR(i, system, 1000, &mut 0, null_mut()));
    refused!(CreateVulkanDeviceKHR(i, null(), null_mut(), null_mut()));
    refused!(CreateSession(i, null(), null_mut()));
    refused!(GetReferenceSpaceBoundsRect(s, xr::ReferenceSpaceType::LOCAL, null_mut()));
    refused!(CreateReferenceSpace(s, null(), null_mut()));
    refused!(CreateActionSpace(s, null(), null_mut()));
    refused!(LocateSpace(at, at, now, null_mut()));
    refused!(LocateViews(s, null(), null_mut(), 0, null_mut(), null_mut()));
    refused!(CreateSwapchain(s, null(), null_mut()));
    refused!(WaitFrame(s, null(), null_mut()));
    refused!(ConvertTimeToTimespecTimeKHR(i, now, null_mut()));
    refused!(ConvertTimespecTimeToTimeKHR(i, null(), &mut { now }));
    refused!(CreateActionSet(i, null(), null_mut()));
    refused!(CreateAction(set, null(), null_mut()));
    refused!(SuggestInteractionProfileBindings(i, null()));
    refused!(AttachSessionActionSets(s, null()));
    let mut attach: xr::SessionActionSetsAttachInfo = unsafe { std::mem::zeroed() };
    attach.ty = xr::StructureType::SESSION_ACTION_SETS_ATTACH_INFO;
    attach.count_action_sets = 4;
    refused!(AttachSessionActionSets(s, &attach));
    attach.count_action_sets = 1;
    attach.action_sets = &set;
    unsafe { assert_eq!(xr_call!(i, AttachSessionActionSets(s, &attach)), R::SUCCESS) };
    refused!(GetActionStateBoolean(s, &state_info(jump), null_mut()));
    refused!(GetCurrentInteractionProfile(s, some, null_mut()));
    let mut asked: xr::BoundSourcesForActionEnumerateInfo = unsafe { std::mem::zeroed() };
    asked.ty = xr::StructureType::BOUND_SOURCES_FOR_ACTION_ENUMERATE_INFO;
    asked.action = jump;
    refused!(EnumerateBoundSourcesForAction(s, &asked, 0, null_mut(), null_mut()));

    // A chain whose last names its first.
    let mut round = xr::BaseInStructure { ty: xr::StructureType::UNKNOWN, next: null() };
    round.next = &round;
    let mut create: xr::SessionCreateInfo = unsafe { std::mem::zeroed() };
    create.ty = xr::StructureType::SESSION_CREATE_INFO;
    create.next = &round as *const _ as *const _;
    create.system_id = system;
    match apart(|| unsafe { xr_call!(i, CreateSession(i, &create, &mut { s })) }) {
        Ok(R::ERROR_GRAPHICS_DEVICE_INVALID) => {}
        other => wrong.push(format!("xrCreateSession with a chain without an end: {other:?}")),
    }

    // More layers than may be, counted past what the game holds.
    {
        let running = SESSIONS.get(s.into_raw()).unwrap();
        let mut run = running.run.lock().unwrap();
        (run.begun, run.frame_open) = (true, true);
    }
    let layer = [null::<xr::CompositionLayerBaseHeader>(); 1];
    let mut end: xr::FrameEndInfo = unsafe { std::mem::zeroed() };
    end.ty = xr::StructureType::FRAME_END_INFO;
    end.display_time = now;
    end.environment_blend_mode = xr::EnvironmentBlendMode::OPAQUE;
    end.layer_count = u32::MAX;
    end.layers = layer.as_ptr();
    match apart(|| unsafe { xr_call!(i, EndFrame(s, &end)) }) {
        Ok(R::ERROR_LAYER_LIMIT_EXCEEDED) => {}
        other => wrong.push(format!("xrEndFrame with four thousand million layers: {other:?}")),
    }
    end.layer_count = 1;
    end.layers = null();
    refused!(EndFrame(s, &end));

    // A moment past what a time can say.
    let far = libc::timespec { tv_sec: i64::MAX / 1000, tv_nsec: 0 };
    match apart(|| unsafe { xr_call!(i, ConvertTimespecTimeToTimeKHR(i, &far, &mut { now })) }) {
        Ok(R::ERROR_TIME_INVALID) => {}
        other => wrong.push(format!("xrConvertTimespecTimeToTimeKHR of the year 300 million: {other:?}")),
    }
    // A place that is no place.
    let mut nowhere = xr::ReferenceSpaceCreateInfo {
        ty: xr::StructureType::REFERENCE_SPACE_CREATE_INFO,
        next: null(),
        reference_space_type: xr::ReferenceSpaceType::LOCAL,
        pose_in_reference_space: posef(),
    };
    nowhere.pose_in_reference_space.position.x = f32::NAN;
    match apart(|| unsafe { xr_call!(i, CreateReferenceSpace(s, &nowhere, &mut { at })) }) {
        Ok(R::ERROR_POSE_INVALID) => {}
        other => wrong.push(format!("xrCreateReferenceSpace at NaN: {other:?}")),
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    unsafe { assert_eq!(xr_call!(i, DestroyInstance(i)), R::SUCCESS) };
}

/// A swapchain that cannot be had is refused: one of six faces, for a cube, was made with one; one
/// of no size, or of more than the GPU can make, was handed to its driver, and AMD's ends the game.
#[test]
fn a_swapchain_that_cannot_be_had_is_refused() {
    let _none = no_room();
    let instance = instance(0, VULKAN);
    let Some(gpu) = Gpu::open(instance) else { return };
    let session = gpu.session(instance);
    let mut wrong = Vec::new();
    let mut made = |what: &str, change: &dyn Fn(&mut xr::SwapchainCreateInfo), want: R| {
        let mut info = swapchain_info(vk::Format::R8G8B8A8_SRGB, 64, 64);
        change(&mut info);
        let mut out = xr::Swapchain::from_raw(0);
        let said = unsafe { xr_call!(instance, CreateSwapchain(session, &info, &mut out)) };
        eprintln!("{what}: {said:?}");
        if said != want {
            wrong.push(format!("{what}: {said:?}"));
        }
    };
    made("one", &|_| {}, R::SUCCESS);
    made("a cube", &|i| i.face_count = 6, R::ERROR_FEATURE_UNSUPPORTED);
    made("a width of nothing", &|i| i.width = 0, R::ERROR_VALIDATION_FAILURE);
    made("a height of nothing", &|i| i.height = 0, R::ERROR_VALIDATION_FAILURE);
    made("wider than the GPU can", &|i| i.width = 1 << 20, R::ERROR_VALIDATION_FAILURE);
    made("as wide as can be written", &|i| i.width = u32::MAX, R::ERROR_VALIDATION_FAILURE);
    made("more layers than the GPU can", &|i| i.array_size = 1 << 20, R::ERROR_VALIDATION_FAILURE);
    made("a format never offered", &|i| i.format = 9999, R::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED);
    made("a format's number and more", &|i| i.format += 1 << 32, R::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    unsafe { assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS) };
}

/// Every format a game is offered is one this GPU makes: a game takes the first it knows.
#[test]
fn every_format_offered_can_be_had() {
    let _none = no_room();
    let instance = instance(0, VULKAN);
    let Some(gpu) = Gpu::open(instance) else { return };
    let session = gpu.session(instance);
    let mut formats = [0i64; 32];
    let mut count = 0;
    unsafe { assert_eq!(xr_call!(instance, EnumerateSwapchainFormats(session, 32, &mut count, formats.as_mut_ptr())), R::SUCCESS) };
    for format in &formats[..count as usize] {
        let format = vk::Format::from_raw(*format as i32);
        let mut info = swapchain_info(format, 256, 256);
        if crate::vk::is_depth(format) {
            info.usage_flags = xr::SwapchainUsageFlags::DEPTH_STENCIL_ATTACHMENT;
        }
        let known = unsafe {
            gpu.vk.get_physical_device_image_format_properties(
                gpu.physical,
                format,
                vk::ImageType::TYPE_2D,
                vk::ImageTiling::OPTIMAL,
                if crate::vk::is_depth(format) { vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT } else { vk::ImageUsageFlags::COLOR_ATTACHMENT },
                vk::ImageCreateFlags::empty(),
            )
        };
        let mut swapchain = xr::Swapchain::from_raw(0);
        let said = unsafe { xr_call!(instance, CreateSwapchain(session, &info, &mut swapchain)) };
        eprintln!("{format:?}: {said:?}, the GPU {}", if known.is_ok() { "has it" } else { "does not have it" });
        assert!(known.is_ok() && said == R::SUCCESS, "{format:?}: {said:?}, {known:?}");
    }
    unsafe { assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS) };
}

/// A game's whole life with a room, many times over: its pictures are shown, for the head they
/// were drawn for; a room that keeps them all costs it frames and not its loop; the window closed
/// stops it; and nothing of it is left -- no image, no descriptor, no thread.
#[test]
fn a_game_comes_and_goes_and_leaves_nothing() {
    let room = Room::open();
    let instance = instance(0, VULKAN);
    let Some(gpu) = Gpu::open(instance) else { return };
    let held = |what: &str| std::fs::read_dir(format!("/proc/self/{what}")).unwrap().count();
    let mut first = (0, 0);
    for n in 0..30 {
        room.head(0.1 * n as f32);
        let session = gpu.session(instance);
        let images = SESSIONS.get(session.into_raw()).unwrap().vk.as_ref().unwrap().alive.clone();
        let game = Game::begin(instance, session, (320, 180));
        room.manner.keeps_pictures.store(n % 2 == 1, std::sync::atomic::Ordering::Release);
        let before = room.told.lock().unwrap().pictures.len();
        if !game.shows() {
            return;
        }
        for k in 1..8 {
            room.head(0.1 * n as f32);
            game.draw();
            assert_eq!(game.frame().0, R::SUCCESS);
            // Each as it is shown, but in a room that keeps them, where three are all there are.
            let shown = if n % 2 == 1 { (k + 1).min(3) } else { k + 1 };
            assert!(room.is_told(|told| told.pictures.len() == before + shown), "game {n}: not {shown} pictures shown");
        }
        {
            let told = room.told.lock().unwrap();
            assert_eq!(told.pictures.last(), Some(&(640, 180)));
            let (token, [x, _, z, w]) = *told.frame_poses.last().unwrap();
            assert!(token == 1 && x.abs() < 5 && z.abs() < 5 && w > 0, "{token} {x} {z} {w}");
        }
        states(instance);
        room.manner.close.store(true, std::sync::atomic::Ordering::Release);
        assert!(until(|| states(instance).last() == Some(&xr::SessionState::STOPPING)));
        assert_eq!(images.load(std::sync::atomic::Ordering::SeqCst), 6);
        unsafe {
            assert_eq!(xr_call!(instance, EndSession(session)), R::SUCCESS);
            assert_eq!(xr_call!(instance, DestroySession(session)), R::SUCCESS);
        }
        assert_eq!(images.load(std::sync::atomic::Ordering::SeqCst), 0);
        std::thread::sleep(Duration::from_millis(50));
        let now = (held("fd"), held("task"));
        if n == 1 {
            first = now;
        }
        assert!(n < 2 || (now.0 <= first.0 && now.1 <= first.1), "after {n} games: {now:?} descriptors and threads, {first:?} at first");
    }
    unsafe { assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS) };
}

/// The calls of a frame loop in every order but the right one, by handles that were, are and never
/// have been: refused or done, and the game goes on.
#[test]
fn calls_in_any_order_end_nothing() {
    let room = Room::open();
    let i = instance(1, VULKAN);
    let Some(gpu) = Gpu::open(i) else { return };
    room.head(0.0);
    let mut at = 0x5eed_0b24u64;
    let mut next = |below: usize| {
        at ^= at << 13;
        at ^= at >> 7;
        at ^= at << 17;
        (at >> 11) as usize % below
    };
    let set = action_set(i, "play");
    let jump = action(i, set, "jump", xr::ActionType::BOOLEAN_INPUT);
    let (mut sessions, mut chains, mut spaces) = (vec![gpu.session(i)], vec![xr::Swapchain::from_raw(7)], vec![xr::Space::from_raw(0)]);
    let mut said = std::collections::BTreeMap::<String, usize>::new();
    let now = || xr::Time::from_nanos(crate::time::now_ns());
    for step in 0..4000 {
        room.head(0.0);
        let s = sessions[next(sessions.len())];
        let c = chains[next(chains.len())];
        let (a, b) = (spaces[next(spaces.len())], spaces[next(spaces.len())]);
        let (name, result) = unsafe {
            match next(24) {
                0 if step % 20 == 0 => {
                    sessions.push(gpu.session(i));
                    ("session", R::SUCCESS)
                }
                1 if step % 7 == 0 => ("destroy session", xr_call!(i, DestroySession(s))),
                2 => {
                    let begin = xr::SessionBeginInfo { ty: xr::StructureType::SESSION_BEGIN_INFO, next: std::ptr::null(), primary_view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO };
                    ("begin session", xr_call!(i, BeginSession(s, &begin)))
                }
                3 if step % 5 == 0 => ("exit", xr_call!(i, RequestExitSession(s))),
                4 => ("end session", xr_call!(i, EndSession(s))),
                5 | 6 => {
                    let info = swapchain_info(vk::Format::B8G8R8A8_UNORM, 64 + next(64) as u32, 64);
                    let mut out = xr::Swapchain::from_raw(0);
                    let r = xr_call!(i, CreateSwapchain(s, &info, &mut out));
                    if r == R::SUCCESS {
                        chains.push(out);
                    }
                    ("swapchain", r)
                }
                7 if step % 3 == 0 => ("destroy swapchain", xr_call!(i, DestroySwapchain(c))),
                8 | 9 => ("acquire", xr_call!(i, AcquireSwapchainImage(c, std::ptr::null(), &mut 0))),
                10 | 11 => ("wait image", xr_call!(i, WaitSwapchainImage(c, std::ptr::null()))),
                12 | 13 => ("release", xr_call!(i, ReleaseSwapchainImage(c, std::ptr::null()))),
                14 | 15 => ("wait", xr_call!(i, WaitFrame(s, std::ptr::null(), &mut std::mem::zeroed()))),
                16 | 17 => ("begin", xr_call!(i, BeginFrame(s, std::ptr::null()))),
                18 | 19 => {
                    let mut quad: xr::CompositionLayerQuad = std::mem::zeroed();
                    quad.ty = xr::StructureType::COMPOSITION_LAYER_QUAD;
                    quad.space = a;
                    quad.sub_image.swapchain = c;
                    quad.sub_image.image_rect.extent = xr::Extent2Di { width: 1 + next(64) as i32, height: 64 };
                    quad.pose = posef();
                    quad.pose.position.z = -1.0;
                    quad.size = xr::Extent2Df { width: next(3) as f32, height: 1.0 };
                    let layers = [&quad as *const _ as *const xr::CompositionLayerBaseHeader; 2];
                    let end = xr::FrameEndInfo {
                        ty: xr::StructureType::FRAME_END_INFO,
                        next: std::ptr::null(),
                        display_time: now(),
                        environment_blend_mode: xr::EnvironmentBlendMode::OPAQUE,
                        layer_count: next(3) as u32,
                        layers: layers.as_ptr(),
                    };
                    ("end", xr_call!(i, EndFrame(s, &end)))
                }
                20 => {
                    let info = xr::ReferenceSpaceCreateInfo { ty: xr::StructureType::REFERENCE_SPACE_CREATE_INFO, next: std::ptr::null(), reference_space_type: xr::ReferenceSpaceType::STAGE, pose_in_reference_space: posef() };
                    let mut out = xr::Space::from_raw(0);
                    let r = xr_call!(i, CreateReferenceSpace(s, &info, &mut out));
                    if r == R::SUCCESS {
                        spaces.push(out);
                    }
                    ("space", r)
                }
                21 => ("locate", xr_call!(i, LocateSpace(a, b, now(), &mut std::mem::zeroed()))),
                22 => ("sync", sync(i, s, &[set])),
                _ => ("read", xr_call!(i, GetActionStateBoolean(s, &state_info(jump), &mut std::mem::zeroed()))),
            }
        };
        *said.entry(format!("{name}: {result:?}")).or_default() += 1;
        // (`xrEndFrame` fails so where this machine's Vulkan has no memory to show a room.)
        assert!(result != R::ERROR_VALIDATION_FAILURE && (result != R::ERROR_RUNTIME_FAILURE || name == "end"), "{name}: {result:?}");
    }
    eprintln!("{said:#?}");
    assert!(said.keys().any(|k| k == "end: SUCCESS") && said.keys().any(|k| k == "end: ERROR_HANDLE_INVALID"), "{said:?}");
    unsafe { assert_eq!(xr_call!(i, DestroyInstance(i)), R::SUCCESS) };
    assert!(SWAPCHAINS.all().iter().all(|c| !sessions.iter().any(|s| s.into_raw() == c.session)));
}

/// The same life of a game that draws with OpenGL: shown, and gone with its textures, which it
/// left to go with its session.
#[test]
fn an_opengl_game_is_shown_and_leaves_nothing() {
    let room = Room::open();
    let instance = instance(0, &["XR_KHR_opengl_enable"]);
    let Some(gl) = Gl::open() else { return };
    room.head(0.0);
    // Refused, where OpenGL's GPU is not one that Vulkan has here (`VK_DRIVER_FILES` naming lavapipe):
    // the game ended in its driver at its first swapchain.
    let session = match gl.session(instance) {
        Ok(session) => session,
        Err(said) => {
            assert_eq!(said, R::ERROR_GRAPHICS_DEVICE_INVALID);
            return eprintln!("NOT RUN: this OpenGL and this Vulkan do not share");
        }
    };
    let images = SESSIONS.get(session.into_raw()).unwrap().vk.as_ref().unwrap().alive.clone();
    let game = Game::begin_gl(instance, session, (320, 180));
    let textures = SWAPCHAINS.get(game.swapchain.into_raw()).unwrap().gl.as_ref().unwrap().textures.clone();
    let is_texture: unsafe extern "C" fn(u32) -> u8 = unsafe { gl.gl("glIsTexture") };
    if !game.shows() {
        return;
    }
    for _ in 0..6 {
        room.head(0.0);
        game.draw();
        assert_eq!(game.frame().0, R::SUCCESS);
    }
    assert!(room.is_told(|told| told.pictures.last() == Some(&(640, 180))));
    assert!(textures.iter().all(|t| unsafe { is_texture(*t) } == 1));
    assert_eq!(images.load(std::sync::atomic::Ordering::SeqCst), 6);
    unsafe { assert_eq!(xr_call!(instance, DestroySession(session)), R::SUCCESS) };
    assert_eq!(images.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(textures.iter().all(|t| unsafe { is_texture(*t) } == 0), "its textures are still there");
    unsafe { assert_eq!(xr_call!(instance, DestroyInstance(instance)), R::SUCCESS) };
}
