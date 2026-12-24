//! Sound going into the graph, and coming out of it.

use std::ffi::{c_char, c_int, c_void, CString};
use std::mem::size_of;
use std::sync::atomic::{fence, AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;

use crate::abi::{self, pw_stream, spa_hook, spa_io_rate_match, spa_pod, Library};
use crate::client::{Command, Shared};
use crate::pod;

/// What a sample is.
pub trait Sample: Copy + Send + 'static {
    #[doc(hidden)]
    const FORMAT: u32;
    const SILENCE: Self;
}

// Little-endian, as every machine this runs on is.
impl Sample for i16 {
    const FORMAT: u32 = 259;
    const SILENCE: i16 = 0;
}
impl Sample for f32 {
    const FORMAT: u32 = 283;
    const SILENCE: f32 = 0.0;
}

/// What a stream is to be.
#[derive(Debug, Clone, Copy)]
pub struct Wish<'a> {
    /// What it is called where streams are listed.
    pub name: &'a str,
    /// What it says of itself (`node.name`, `target.object`, `node.latency`, ...). One that says that its
    /// `media.class` is `Audio/Sink` or `Audio/Source` is a device, which applications can choose; any other is
    /// a stream of this program's, which the session manager joins to a device.
    pub properties: &'a [(&'a str, &'a str)],
    /// How many samples a second.
    pub rate: u32,
    /// Its channels, by where each is ([`crate::position`]).
    pub positions: &'a [u32],
}

/// What is asked for a sound's next samples, on PipeWire's own thread, while the sound card waits: it must
/// neither wait for anybody, nor take memory, nor give any back.
pub trait Fills<S>: Send + 'static {
    /// The next of it, for all of `out`: interleaved, silence where there is none.
    fn fill(&mut self, out: &mut [S]);

    /// Whether there is nothing to play and has not been for long, so that the output may sleep. It is not
    /// asked again until [`Stream::plays_on`], which is to be called after whatever would change this.
    fn rests(&self) -> bool {
        false
    }
}

impl<S, F: FnMut(&mut [S]) + Send + 'static> Fills<S> for F {
    fn fill(&mut self, out: &mut [S]) {
        self(out);
    }
}

/// What has become of a stream, told on the connection's thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// It is in the graph, where others see it.
    There,
    /// It has so many channels, and is handed samples or asked for them from now on.
    Channels(usize),
    /// It has gone with PipeWire, and is made again as that is back.
    Gone,
    /// It could not be made, or somebody has ended it. It is made again with the next that happens in the graph, or
    /// that there is to play ([`Stream::plays_on`]), a second after it was made at the soonest.
    Failed(String),
}

/// A sound in the graph, for as long as this is held.
pub struct Stream {
    pub(crate) id: u64,
    pub(crate) to: Arc<Shared>,
    pub(crate) resting: Arc<AtomicBool>,
}

impl Stream {
    /// There may be something to play again. Costs nothing where it was not resting; see [`Fills::rests`].
    pub fn plays_on(&self) {
        self.handle().now();
    }

    /// For whoever plays into it and does not hold it.
    pub(crate) fn handle(&self) -> PlaysOn {
        PlaysOn { to: self.to.clone(), resting: self.resting.clone() }
    }
}

/// What [`Stream::plays_on`] does.
pub(crate) struct PlaysOn {
    to: Arc<Shared>,
    resting: Arc<AtomicBool>,
}

impl PlaysOn {
    pub(crate) fn now(&self) {
        // What was just given comes before the look, for the other side too: see `on_process`.
        fence(SeqCst);
        if self.resting.load(SeqCst) && self.resting.swap(false, SeqCst) {
            self.to.ring();
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.to.tell(Command::Remove(self.id));
    }
}

/// What is handed on, whatever its samples are. The slices are whole frames.
pub(crate) enum Runs {
    Plays { fill: Box<dyn FnMut(*mut c_void, usize) + Send>, rests: Box<dyn Fn() -> bool + Send> },
    Records(Box<dyn FnMut(*const c_void, usize) + Send>),
}

/// A wish as it is kept, so that the stream can be made for each connection.
pub(crate) struct Kept {
    pub name: CString,
    pub properties: Vec<(String, String)>,
    pub format: Vec<u64>,
    pub autoconnect: bool,
    /// Bytes in a sample, and how many of them in a frame are asked for.
    pub sample: usize,
    pub channels: usize,
    /// None while a stream has it.
    pub runs: Option<Runs>,
    pub resting: Arc<AtomicBool>,
    pub told: Box<dyn FnMut(State) + Send>,
}

impl Kept {
    fn new<S: Sample>(wish: &Wish, runs: Runs, told: Box<dyn FnMut(State) + Send>) -> Kept {
        let device = wish.properties.iter().any(|(key, _)| *key == "media.class");
        let direction = if matches!(runs, Runs::Plays { .. }) { "Playback" } else { "Capture" };
        // A sound that goes from an application into a device that is a stream too has no sound card to run it, and
        // is run by PipeWire's own clock. Said of itself in later versions; not in 0.3.48.
        let ours = [("media.type", "Audio"), ("media.category", direction), ("node.want-driver", "true")];
        let properties = ours.iter().chain(wish.properties).map(|(key, value)| (key.to_string(), value.to_string())).collect();
        Kept {
            name: text(wish.name),
            properties,
            format: pod::format(S::FORMAT, wish.rate, wish.positions),
            autoconnect: !device,
            sample: size_of::<S>(),
            channels: wish.positions.len(),
            runs: Some(runs),
            resting: Arc::default(),
            told,
        }
    }

    pub(crate) fn plays<S: Sample>(wish: &Wish, fills: impl Fills<S>, told: Box<dyn FnMut(State) + Send>) -> Kept {
        // Both closures are called on one thread, one after the other: see `on_process`.
        struct Shared<F>(std::cell::UnsafeCell<F>);
        // SAFETY: as above.
        unsafe impl<F: Send> Sync for Shared<F> {}
        let fills = Arc::new(Shared(std::cell::UnsafeCell::new(fills)));
        let asks = fills.clone();
        Kept::new::<S>(
            wish,
            Runs::Plays {
                // SAFETY: as above; and the samples are PipeWire's buffer, which is this stream's until it is given back.
                fill: Box::new(move |out, bytes| unsafe {
                    let fills = &fills;
                    (*fills.0.get()).fill(std::slice::from_raw_parts_mut(out.cast(), bytes / size_of::<S>()))
                }),
                // SAFETY: as above.
                rests: Box::new(move || unsafe {
                    let asks = &asks;
                    (*asks.0.get()).rests()
                }),
            },
            told,
        )
    }

    pub(crate) fn records<S: Sample>(wish: &Wish, mut takes: impl FnMut(&[S]) + Send + 'static, told: Box<dyn FnMut(State) + Send>) -> Kept {
        // SAFETY: PipeWire's buffer, which is this stream's until it is given back.
        let takes = move |from: *const c_void, bytes: usize| takes(unsafe { std::slice::from_raw_parts(from.cast(), bytes / size_of::<S>()) });
        Kept::new::<S>(wish, Runs::Records(Box::new(takes)), told)
    }
}

/// A text without what C ends one with.
pub(crate) fn text(text: &str) -> CString {
    CString::new(text.replace('\0', " ")).expect("there is none left")
}

/// What PipeWire's thread has of a stream.
struct Running {
    library: &'static Library,
    raw: *mut pw_stream,
    runs: Runs,
    /// Bytes in a sample, and in a frame of the format it has come to.
    sample: usize,
    frame: AtomicUsize,
    /// Where the graph says how much is asked for, before 0.3.50.
    asked: *const spa_io_rate_match,
    resting: Arc<AtomicBool>,
    bell: Arc<Shared>,
    /// Told on the connection's thread, and read there.
    news: std::cell::RefCell<Vec<News>>,
}

/// What a stream's own events said, kept until the library has been left again.
pub(crate) enum News {
    State(c_int, Option<String>),
    Channels(usize),
}

/// A stream in the graph. Made, asked and ended on the connection's thread.
pub(crate) struct Made {
    running: *mut Running,
    hook: *mut spa_hook,
    /// Whether it has been there.
    pub there: bool,
    asleep: bool,
}

static EVENTS: abi::pw_stream_events = abi::pw_stream_events {
    version: 0,
    destroy: std::ptr::null(),
    state_changed: Some(on_state),
    control_info: std::ptr::null(),
    io_changed: Some(on_io),
    param_changed: Some(on_param),
    add_buffer: std::ptr::null(),
    remove_buffer: std::ptr::null(),
    process: Some(on_process),
    drained: std::ptr::null(),
    command: std::ptr::null(),
    trigger_done: std::ptr::null(),
};

impl Made {
    /// SAFETY: `core` is a connection of this thread's.
    pub(crate) unsafe fn make(library: &'static Library, core: *mut abi::spa_interface, kept: &mut Kept, all_say: &[(String, String)], bell: &Arc<Shared>) -> Result<Made, String> {
        let properties = crate::client::new_properties(library, &[all_say, &kept.properties].concat());
        let raw = (library.pw_stream_new)(core, kept.name.as_ptr(), properties);
        if raw.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let runs = kept.runs.take().expect("one stream has it at a time");
        let (direction, resting) = (if matches!(runs, Runs::Plays { .. }) { abi::DIRECTION_OUTPUT } else { abi::DIRECTION_INPUT }, kept.resting.clone());
        resting.store(false, SeqCst);
        let running = Box::into_raw(Box::new(Running { library, raw, runs, sample: kept.sample, frame: (kept.sample * kept.channels).into(), asked: std::ptr::null(), resting, bell: bell.clone(), news: Default::default() }));
        let hook = Box::into_raw(Box::new(std::mem::zeroed()));
        (library.pw_stream_add_listener)(raw, hook, &EVENTS, running.cast());
        let made = Made { running, hook, there: false, asleep: false };
        let autoconnect = if kept.autoconnect { abi::STREAM_AUTOCONNECT } else { 0 };
        let mut format: [*const spa_pod; 1] = [kept.format.as_ptr().cast()];
        let connected = (library.pw_stream_connect)(raw, direction, abi::ANY, autoconnect | abi::STREAM_MAP_BUFFERS | abi::STREAM_RT_PROCESS, format.as_mut_ptr(), 1);
        if connected < 0 {
            made.end(kept);
            return Err(std::io::Error::from_raw_os_error(-connected).to_string());
        }
        Ok(made)
    }

    /// SAFETY: this and all below on the connection's thread, while the connection is there.
    pub(crate) unsafe fn end(self, kept: &mut Kept) {
        // It is not run any more once this returns.
        ((*self.running).library.pw_stream_destroy)((*self.running).raw);
        kept.runs = Some(Box::from_raw(self.running).runs);
        drop(Box::from_raw(self.hook));
    }

    pub(crate) unsafe fn news(&self) -> Vec<News> {
        std::mem::take(&mut *(*self.running).news.borrow_mut())
    }

    /// Whether it is in error itself, which it does not leave again; and not only been told of one.
    pub(crate) unsafe fn is_broken(&self) -> bool {
        ((*self.running).library.pw_stream_get_state)((*self.running).raw, std::ptr::null_mut()) == abi::STREAM_ERROR
    }

    /// Has the output sleep where there is nothing to play, and wakes it where there is again.
    pub(crate) unsafe fn rest(&mut self) {
        let resting = (*self.running).resting.load(SeqCst);
        if std::mem::replace(&mut self.asleep, resting) != resting {
            ((*self.running).library.pw_stream_set_active)((*self.running).raw, !resting);
        }
    }
}

unsafe extern "C" fn on_state(data: *mut c_void, _: c_int, state: c_int, error: *const c_char) {
    let running = data as *const Running;
    (*running).news.borrow_mut().push(News::State(state, abi::text(error)));
}

unsafe extern "C" fn on_param(data: *mut c_void, id: u32, param: *const spa_pod) {
    let running = data as *const Running;
    if let (pod::FORMAT, Some(channels @ 1..)) = (id, pod::channels(param)) {
        (*running).frame.store((*running).sample * channels as usize, SeqCst);
        (*running).news.borrow_mut().push(News::Channels(channels as usize));
    }
}

/// Told before the stream runs, or while it stands still.
unsafe extern "C" fn on_io(data: *mut c_void, id: u32, area: *mut c_void, size: u32) {
    if id == abi::IO_RATE_MATCH {
        let there = !area.is_null() && size as usize >= size_of::<spa_io_rate_match>();
        std::ptr::addr_of_mut!((*(data as *mut Running)).asked).write_volatile(if there { area.cast() } else { std::ptr::null() });
    }
}

/// On PipeWire's thread, once for each cycle of the graph.
unsafe extern "C" fn on_process(data: *mut c_void) {
    let running = data as *mut Running;
    let (library, raw) = ((*running).library, (*running).raw);
    let buffer = (library.pw_stream_dequeue_buffer)(raw);
    if buffer.is_null() {
        return;
    }
    let sound = &*(*buffer).buffer;
    if sound.n_datas > 0 && !(*sound.datas).data.is_null() && (*sound.datas).data.cast::<f32>().is_aligned() {
        let (part, frame) = (&*sound.datas, (*running).frame.load(SeqCst));
        let chunk = &mut *part.chunk;
        match &mut (*running).runs {
            Runs::Plays { fill, rests } => {
                // How many frames are asked for in this cycle, which is not how many the buffer can hold: that is
                // made for the longest cycle there may be. To fill it whole would take more out of a sound with
                // every cycle than goes into it.
                let asked = match (*running).asked.as_ref() {
                    _ if library.says_how_many() => (*buffer).requested as usize,
                    Some(asked) => std::ptr::addr_of!(asked.size).read_volatile() as usize,
                    None => 0,
                };
                let room = part.maxsize as usize / frame;
                let bytes = if asked > 0 { asked.min(room) } else { room } * frame;
                fill(part.data, bytes);
                chunk.offset = 0;
                chunk.stride = frame as i32;
                chunk.size = bytes as u32;
                // Either whoever has just given it something sees that it rests, or it is seen here that there is
                // something: so nothing waits before an output that sleeps. That holds by the two fences alone, one
                // on each side between what it says and what it looks at. What is given is counted with `Release`,
                // and without a fence the look at `resting` may come before that count is seen here, on x86 too.
                let resting = &(*running).resting;
                if rests() && !resting.swap(true, SeqCst) {
                    fence(SeqCst);
                    if !rests() {
                        resting.store(false, SeqCst);
                    }
                    (*running).bell.ring();
                }
            }
            Runs::Records(take) => {
                let offset = (chunk.offset as usize).min(part.maxsize as usize);
                let bytes = (chunk.size as usize).min(part.maxsize as usize - offset) / frame * frame;
                if bytes > 0 && offset.is_multiple_of(size_of::<f32>()) {
                    take(part.data.cast::<u8>().add(offset).cast(), bytes);
                }
            }
        }
    }
    (library.pw_stream_queue_buffer)(raw, buffer);
}
