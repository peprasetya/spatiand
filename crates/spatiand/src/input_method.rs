//! Plasma's input method, for dictation on the Deck's desktop: `spatiand --input-method`, started
//! by KWin itself (the program its settings name, `kwinrc` `[Wayland]` `InputMethod`, a desktop
//! entry `tools/install-desktop-apps.sh` writes). It gives a window what is said as text, accents
//! and all, where a keyboard can give it only keys.
//!
//! KWin hands it a Wayland connection of its own (`WAYLAND_SOCKET`), the only one offered
//! `zwp_input_method_v1`, and gives it a context while the window in front has a text field
//! taking text (text-input v2 or v3: Qt's, GTK's, Firefox's, SpatiMesh's), taken away again
//! when it has none; text committed on the context is that field's (KWin's `commitString`).
//! It shows nothing -- no panel, no keys -- and asks for no keyboard grab: typing goes past it.
//!
//! Dictation ([`crate::desktop_dictation`]) runs apart, switched from the menu, and hands it what
//! was heard on a socket of the user's, [`commit`]; the answer says whether a field took it, and
//! where none did (an X11 program, a window with no text input) dictation types keys as before.
//! Both wait on what comes -- the compositor's events, a connection -- and nothing else.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use wayland_client::protocol::wl_registry;
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::input_method::zv1::client::zwp_input_method_context_v1::{self, ZwpInputMethodContextV1};
use wayland_protocols::wp::input_method::zv1::client::zwp_input_method_v1::{self, ZwpInputMethodV1};

/// What a field said it took, and what it did not.
const TAKEN: &[u8] = b"taken\n";
const NO_FIELD: &[u8] = b"no field\n";
/// More than any phrase: what is said is cut into phrases by its pauses.
const LONGEST: u64 = 64 * 1024;

/// Where it listens: in the user's own runtime folder, which nobody else can open.
fn socket_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("spatiand-input-method"))
}

/// The field in front, while there is one: its context and the serial of its last state.
#[derive(Default)]
struct Field {
    context: Option<ZwpInputMethodContextV1>,
    serial: u32,
}

struct State {
    field: Arc<Mutex<Field>>,
    method: Option<ZwpInputMethodV1>,
}

/// Until KWin closes its connection: as it ends, or as another input method is chosen.
pub fn run() -> Result<(), String> {
    if std::env::var_os("WAYLAND_SOCKET").is_none() {
        return Err("an input method is started by KWin, as its settings name it (kwinrc [Wayland] InputMethod)".into());
    }
    let connection = Connection::connect_to_env().map_err(|e| format!("no connection from KWin: {e}"))?;
    let mut queue = connection.new_event_queue();
    let handle = queue.handle();
    connection.display().get_registry(&handle, ());
    let field = Arc::new(Mutex::new(Field::default()));
    let mut state = State { field: field.clone(), method: None };
    queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
    if state.method.is_none() {
        return Err("KWin offers no zwp_input_method_v1 on this connection".into());
    }

    let path = socket_path().ok_or("no XDG_RUNTIME_DIR")?;
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    log::info!("input method: ready, text taken at {}", path.display());
    let committing = connection.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            take(stream, &field, &committing);
        }
    });

    let ended = loop {
        if let Err(e) = queue.blocking_dispatch(&mut state) {
            break e;
        }
    };
    let _ = std::fs::remove_file(&path);
    log::info!("input method: KWin's connection ended ({ended})");
    Ok(())
}

/// One phrase: read to its end, committed to the field if there is one, and said which.
fn take(mut stream: UnixStream, field: &Mutex<Field>, connection: &Connection) {
    let mut text = String::new();
    if (&mut stream).take(LONGEST).read_to_string(&mut text).is_err() {
        return;
    }
    let taken = {
        let field = field.lock().unwrap();
        match &field.context {
            Some(context) if context.is_alive() => {
                context.commit_string(field.serial, text);
                connection.flush().is_ok()
            }
            _ => false,
        }
    };
    let _ = stream.write_all(if taken { TAKEN } else { NO_FIELD });
}

/// What dictation calls: `text` given to the text field in front, through the input method.
/// False where there is no field taking text, or no input method of ours running.
pub fn commit(text: &str) -> bool {
    let Some(path) = socket_path() else { return false };
    let Ok(mut stream) = UnixStream::connect(&path) else { return false };
    if stream.write_all(text.as_bytes()).is_err() || stream.shutdown(std::net::Shutdown::Write).is_err() {
        return false;
    }
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    answer == TAKEN
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, handle: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, .. } = event {
            if interface == ZwpInputMethodV1::interface().name {
                state.method = Some(registry.bind(name, 1, handle, ()));
            }
        }
    }
}

impl Dispatch<ZwpInputMethodV1, ()> for State {
    fn event(state: &mut Self, _: &ZwpInputMethodV1, event: zwp_input_method_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let mut field = state.field.lock().unwrap();
        match event {
            zwp_input_method_v1::Event::Activate { id } => {
                log::info!("input method: a text field is in front");
                if let Some(old) = field.context.replace(id) {
                    old.destroy();
                }
                field.serial = 0;
            }
            zwp_input_method_v1::Event::Deactivate { context } => {
                if field.context.as_ref() == Some(&context) {
                    log::info!("input method: no text field in front");
                    field.context = None;
                }
                context.destroy();
            }
            _ => {}
        }
    }

    event_created_child!(State, ZwpInputMethodV1, [
        zwp_input_method_v1::EVT_ACTIVATE_OPCODE => (ZwpInputMethodContextV1, ()),
    ]);
}

impl Dispatch<ZwpInputMethodContextV1, ()> for State {
    fn event(state: &mut Self, context: &ZwpInputMethodContextV1, event: zwp_input_method_context_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let zwp_input_method_context_v1::Event::CommitState { serial } = event {
            let mut field = state.field.lock().unwrap();
            if field.context.as_ref() == Some(context) {
                field.serial = serial;
            }
        }
    }
}
