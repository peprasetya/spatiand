//! The engine: FFmpeg, with the platform's own decoder under it.
//!
//! Where the Vibrefy port had libmpv, which decided everything itself, this is FFmpeg's
//! libraries and the deciding done here -- because each platform's decoder has to be asked
//! for by name (VideoToolbox, VAAPI, MediaCodec), and because what comes out has to stay on
//! the GPU all the way to the room, which mpv's own renderer does not let it.
//!
//! Three threads, as in every player built on these libraries. One reads the file and sorts
//! its packets into two queues; one decodes pictures; one decodes sound. The sound's clock
//! is the film's clock -- a picture is shown when the sound that goes with it is heard -- and
//! a film with no sound keeps time by the wall.
//!
//! A seek does not stop anything. It moves the reader, and bumps a number (`serial`) that
//! every packet, picture and block of sound carries: whatever still has the old number is
//! from before the seek, and is thrown away wherever it is found.

use std::collections::VecDeque;
use std::ffi::{c_int, c_void, CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use spatiand_ffmpeg::ffi;

use crate::bell::Bell;
use crate::hints::{ContainerHints, ContainerStereo};
use crate::sound::{Block, Sound};
use crate::subs::{self, Cue, Words};
use crate::timing::{self, Landing};

/// How many decoded pictures wait to be shown. Each is a frame of GPU or main memory, and a
/// 4K one is not small: enough to ride out an uneven decode, no more.
const PICTURES_AHEAD: usize = 4;
/// How many pictures are held outside a decoder or a deinterlacer on the GPU, which its pool
/// must keep room for: those waiting to be shown, the one on show and the one the screen lets
/// go of.
pub(crate) const PICTURES_HELD: c_int = PICTURES_AHEAD as c_int + 3;
/// How much of the film the reader keeps ahead of the decoders, in the film's seconds: enough
/// to ride out a network's stumble, no more. Every second of it is a second of the film held in
/// memory and, from a server, fetched at whatever pace the network allows; it was "512 packets
/// or 24 MB", which from a server was the line flat out for many seconds after every pause and
/// seek, and a second film in the room as much again.
const SECONDS_AHEAD: f64 = 4.0;
/// Paused, nothing more is fetched: what is in hand is plenty to start again from.
const SECONDS_AHEAD_PAUSED: f64 = 0.5;
/// Bounds whatever the seconds say, for a file whose packets carry no times.
const PACKETS_AHEAD_BYTES: usize = 24 * 1024 * 1024;
const PACKETS_AHEAD: usize = 512;
/// The most a network stream's connection holds that the reader has not asked for. The
/// system's own grows to many megabytes, all of it fetched whether wanted or not.
const NETWORK_BUFFER: &str = "1048576";

fn error_text(code: c_int) -> String {
    let mut buffer = [0 as std::ffi::c_char; 128];
    unsafe {
        ffi::av_strerror(code, buffer.as_mut_ptr(), buffer.len());
        CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned()
    }
}

/// How a picture's memory is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pixels {
    /// Three planes, eight bits: Y, then U and V at half size each way.
    Planar420,
    /// Three planes like [`Pixels::Planar420`], ten bits in sixteen: what an HDR film is.
    Planar420Ten,
    /// Two planes, eight bits: Y, then U and V interleaved at half size.
    Nv12,
    /// A `CVPixelBuffer` from VideoToolbox, two planes like [`Pixels::Nv12`], on the GPU.
    VideoToolbox,
    /// A ten-bit `CVPixelBuffer` from VideoToolbox: two planes like [`Pixels::VideoToolbox`],
    /// sixteen bits a sample, the ten in the top of them (P010), as [`Pixels::Dmabuf10`] is.
    VideoToolbox10,
    /// A VAAPI surface lent as dmabufs, two planes like [`Pixels::Nv12`], on the GPU.
    Dmabuf,
    /// A ten-bit VAAPI surface lent as dmabufs: two planes like [`Pixels::Dmabuf`], sixteen
    /// bits a sample, the ten in the top of them (P010).
    Dmabuf10,
    /// An Android hardware buffer MediaCodec drew into, YUV in the GPU's own layout, sampled
    /// through the GPU's own conversion (`crate::mediacodec`).
    HardwareBuffer,
}

/// One plane of a [`Pixels::Dmabuf`] picture: where it is in which descriptor.
#[derive(Debug, Clone, Copy)]
pub struct DmabufPlane {
    pub fd: std::os::fd::RawFd,
    pub offset: u32,
    pub pitch: u32,
    pub modifier: u64,
}

// `libavutil/hwcontext_drm.h`, which the bindings do not carry.
#[repr(C)]
struct DrmObject {
    fd: c_int,
    size: usize,
    format_modifier: u64,
}
#[repr(C)]
struct DrmPlane {
    object_index: c_int,
    offset: isize,
    pitch: isize,
}
#[repr(C)]
struct DrmLayer {
    format: u32,
    nb_planes: c_int,
    planes: [DrmPlane; 4],
}
#[repr(C)]
struct DrmFrame {
    nb_objects: c_int,
    objects: [DrmObject; 4],
    nb_layers: c_int,
    layers: [DrmLayer; 4],
}

/// How a picture's numbers become colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour {
    /// BT.709's matrix rather than BT.601's.
    pub hd: bool,
    /// BT.2020's, which outranks both.
    pub wide: bool,
    /// The whole range of a byte, rather than broadcast's 16 to 235.
    pub full_range: bool,
    /// How its numbers stand for light: an ordinary film's gamma, or one of HDR's two curves.
    pub light: Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Light {
    #[default]
    Ordinary,
    /// SMPTE 2084, "PQ": HDR10, and the layer of Dolby Vision that HDR10 players can show.
    Pq,
    /// Hybrid log-gamma: broadcast HDR.
    Hlg,
}

/// One decoded picture, held until it is dropped.
pub struct Picture {
    frame: *mut ffi::AVFrame,
    pub pixels: Pixels,
    pub width: u32,
    pub height: u32,
    /// When it is to be shown, in seconds from the start of the film.
    pub time: f64,
    pub colour: Colour,
    /// Two fields woven, which nothing has made whole: to be drawn with them blended
    /// (`crate::deinterlace`).
    pub fields: bool,
    serial: u64,
    /// A [`Pixels::HardwareBuffer`] picture's place in its reader, given back when dropped.
    #[cfg(target_os = "android")]
    image: Option<crate::mediacodec::Image>,
}

// SAFETY: an AVFrame's buffers are reference counted with atomics, and nothing here writes
// to one after it is made.
unsafe impl Send for Picture {}
unsafe impl Sync for Picture {}

impl Picture {
    /// One plane's bytes and how many of them make a row.
    pub fn plane(&self, index: usize) -> (&[u8], usize) {
        unsafe {
            let frame = &*self.frame;
            let stride = frame.linesize[index] as usize;
            let rows = if index == 0 { self.height as usize } else { (self.height as usize).div_ceil(2) };
            (std::slice::from_raw_parts(frame.data[index], stride * rows), stride)
        }
    }

    /// The planes of a [`Pixels::Dmabuf`] picture, brightness first: however the driver
    /// grouped them into layers, they come out in the order they are in the picture.
    pub fn dmabuf_planes(&self) -> Vec<DmabufPlane> {
        if !matches!(self.pixels, Pixels::Dmabuf | Pixels::Dmabuf10) {
            return Vec::new();
        }
        unsafe {
            let described = &*((*self.frame).data[0] as *const DrmFrame);
            let mut planes = Vec::new();
            for layer in described.layers.iter().take(described.nb_layers.clamp(0, 4) as usize) {
                for plane in layer.planes.iter().take(layer.nb_planes.clamp(0, 4) as usize) {
                    let Some(object) = described.objects.get(plane.object_index.max(0) as usize) else { continue };
                    planes.push(DmabufPlane { fd: object.fd, offset: plane.offset as u32, pitch: plane.pitch as u32, modifier: object.format_modifier });
                }
            }
            planes
        }
    }

    /// The `CVPixelBufferRef`, for a [`Pixels::VideoToolbox`] or [`Pixels::VideoToolbox10`]
    /// picture.
    pub fn pixel_buffer(&self) -> *const c_void {
        unsafe { (*self.frame).data[3] as *const c_void }
    }

    /// The `AHardwareBuffer` of a [`Pixels::HardwareBuffer`] picture, and the part of it that is
    /// picture (left, top, right, bottom, each 0 to 1).
    #[cfg(target_os = "android")]
    pub fn hardware_buffer(&self) -> Option<(*mut c_void, [f32; 4])> {
        self.image.as_ref().map(|image| (image.buffer as *mut c_void, image.crop))
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        unsafe { ffi::av_frame_free(&mut self.frame) };
    }
}

/// A sound track a file offers.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// The stream's number in the file, which choosing it names.
    pub stream: usize,
    pub codec: String,
    pub profile: Option<String>,
    pub channels: u16,
    /// How many channels it is heard with: more than `channels` where objects are mixed to them.
    pub heard: u16,
    pub language: Option<String>,
    pub title: Option<String>,
}

/// What a file turned out to be.
#[derive(Debug, Clone, Default)]
pub struct Info {
    pub duration: f64,
    /// `duration` is judged from the file's size and what has been read of it, and changes as
    /// more is read: a file that keeps no times (`crate::timing`).
    pub duration_guessed: bool,
    pub width: u32,
    pub height: u32,
    /// How wide each of the frame's pixels is, over how tall: 1 for square ones, and 0 where
    /// not known (taken as 1). A DVD's 720 x 576 frame shown at 16:9 is 64/45.
    pub sample_aspect: f64,
    /// How the frame is to be turned and mirrored to be shown the right way up: the stream's
    /// display matrix (a phone's film taken upright is stored on its side). `width` and
    /// `height` are the frame's as stored.
    pub upright: crate::still::Upright,
    pub frame_rate: f64,
    pub video_codec: String,
    /// The platform's decoder is doing the work, and its name.
    pub hardware: Option<&'static str>,
    pub hints: ContainerHints,
    /// The container says the right eye is first. A starting position for a control, not a
    /// fact: see [`ContainerStereo::from_ffmpeg`].
    pub eyes_swapped: bool,
    pub audio: Vec<Track>,
    /// Which of `audio` is playing.
    pub audio_playing: Option<usize>,
    /// The subtitles the file carries. `channels` means nothing for these.
    pub subtitles: Vec<Track>,
    /// Which of `subtitles` is on show, if any.
    pub subtitle_showing: Option<usize>,
}

struct Packet(*mut ffi::AVPacket);
unsafe impl Send for Packet {}
impl Drop for Packet {
    fn drop(&mut self) {
        unsafe { ffi::av_packet_free(&mut self.0) };
    }
}

/// Packets waiting for a decoder. `None` is the end of the file: drain what is in hand.
#[derive(Default)]
struct Queue {
    /// The packets, their bytes, and whether the film is closing: a decoder waiting for a
    /// packet is let go then. Kept under the same lock as the packets so that the word is not
    /// given between a decoder's look and its sleep, and missed.
    packets: Mutex<(VecDeque<(Option<Packet>, u64)>, usize, bool)>,
    /// The film's time of each packet in `packets`, in the same order: NaN where it has none.
    times: Mutex<VecDeque<f64>>,
    arrived: Condvar,
}

impl Queue {
    fn push(&self, packet: Option<Packet>, serial: u64) {
        self.push_at(packet, serial, f64::NAN);
    }

    fn push_at(&self, packet: Option<Packet>, serial: u64, time: f64) {
        let mut held = self.packets.lock().unwrap();
        held.1 += packet.as_ref().map_or(0, |p| unsafe { (*p.0).size.max(0) as usize });
        held.0.push_back((packet, serial));
        self.times.lock().unwrap().push_back(time);
        self.arrived.notify_one();
    }

    /// How many seconds of the film are waiting: from the first packet with a time to the last.
    fn seconds(&self) -> f64 {
        let times = self.times.lock().unwrap();
        let first = times.iter().copied().find(|t| t.is_finite());
        let last = times.iter().rev().copied().find(|t| t.is_finite());
        match (first, last) {
            (Some(first), Some(last)) => (last - first).max(0.0),
            _ => 0.0,
        }
    }

    fn bytes(&self) -> usize {
        self.packets.lock().unwrap().1
    }

    fn clear(&self) {
        let mut held = self.packets.lock().unwrap();
        held.0.clear();
        held.1 = 0;
        self.times.lock().unwrap().clear();
    }

    fn crowded(&self) -> bool {
        self.packets.lock().unwrap().0.len() >= PACKETS_AHEAD
    }

    fn len(&self) -> usize {
        self.packets.lock().unwrap().0.len()
    }

    /// The next packet, waiting for one as long as it takes: `Err` is "none, and the film is
    /// closing". It waited a fiftieth of a second at a time, and each decoder with nothing to do
    /// woke fifty times a second. The reader is told a packet was taken (`taken`): there is
    /// room now.
    fn pop(&self, taken: &Bell) -> Result<(Option<Packet>, u64), ()> {
        let mut held = self.packets.lock().unwrap();
        if held.0.is_empty() && !held.2 {
            held = self.arrived.wait(held).unwrap();
        }
        let (packet, serial) = held.0.pop_front().ok_or(())?;
        held.1 = held.1.saturating_sub(packet.as_ref().map_or(0, |p| unsafe { (*p.0).size.max(0) as usize }));
        self.times.lock().unwrap().pop_front();
        drop(held);
        taken.ring_if_waited();
        Ok((packet, serial))
    }

    /// The film is closing: every decoder waiting for a packet is let go, and none waits again.
    fn close(&self) {
        self.packets.lock().unwrap().2 = true;
        self.arrived.notify_all();
    }
}

/// The film's time, when there is no sound to keep it.
struct Wall {
    /// The film's time at `since`.
    time: f64,
    since: Instant,
}

struct Shared {
    stop: AtomicBool,
    paused: AtomicBool,
    serial: AtomicU64,
    video: Queue,
    audio: Queue,
    pictures: Mutex<VecDeque<Picture>>,
    /// A picture was taken, or everything was thrown away, or the film is closing, or the
    /// decoder is no longer the one: the decoder may make another, or go. Each of these is
    /// changed, or followed, under `pictures`' lock, so the decoder's look before it sleeps
    /// cannot miss one.
    room: Condvar,
    /// Rung for the reader, resting with enough in hand or the file read to its end, when that
    /// may have changed: a packet taken, a seek asked for, the film paused or played on (which
    /// changes how much is enough), the film closing. It slept 8 ms at a time instead, and a
    /// paused film's reader woke 125 times a second to find nothing changed.
    reader: Bell,
    sound: Option<Arc<Sound>>,
    wall: Mutex<Wall>,
    /// Where the reader has been asked to go.
    seek: Mutex<Option<f64>>,
    /// Where the last seek went, and whether a picture from after it has been shown yet.
    target: Mutex<(f64, bool)>,
    /// Which sound stream the reader passes on; changed by choosing a track.
    audio_stream: AtomicU64,
    /// How fast the film is played: 1 is as it was made.
    speed: std::sync::atomic::AtomicU32,
    /// Which subtitle stream the reader passes on, if any.
    subtitle_stream: AtomicU64,
    subtitle: Queue,
    /// The subtitles decoded so far since the last seek, in order of their starts.
    cues: Mutex<Vec<Arc<Cue>>>,
    /// The reader has reached the end of the file.
    read_out: AtomicBool,
    /// And each decoder has emptied what it was given since.
    video_out: AtomicBool,
    audio_out: AtomicBool,
    /// Which picture decoder is the one: one that finds it is not any more stops.
    video_generation: AtomicU64,
    /// When the picture decoder last got anywhere: see `Player::watch_decoder`.
    video_alive: Mutex<Instant>,
    /// The file keeps no times: the reader numbers its packets and the pictures' times are
    /// counted (`crate::timing`). Set by the reader before its first picture packet is given.
    counted: AtomicBool,
    /// Such a film's length as the reader has learnt it so far (an `f64`'s bits; 0 while it is
    /// not known), and whether that is still a guess.
    length: AtomicU64,
    length_guessed: AtomicBool,
    /// The film cannot be moved in: no times, and nowhere to jump to by bytes.
    fixed: AtomicBool,
    /// How many seeks have been asked for, and how many of them the reader has made (or given
    /// up on). Between the two, what is in hand is from before the move and is not shown.
    asked: AtomicU64,
    moved: AtomicU64,
    /// The picture stream's rate as the container has it, for where the codec states none.
    container_rate: (i32, i32),
    /// Since when, after a seek, no sound has been heard while every picture there is room for
    /// waits and nothing more of the sound is coming; and the seek's number + 1 once the film
    /// has gone over to the wall's time for it (see `Player::position`).
    unheard: Mutex<Option<Instant>>,
    walled: AtomicU64,
    /// Why the reader stopped short of the end, if it did: the file could not be read further.
    failed: Mutex<Option<String>>,
    /// The film has pictures that move: not none, and not a song's cover, its one picture. A
    /// film without them has nothing to wait for to be seen.
    pictured: bool,
    /// Its sound has been found gone, and the wall took the time over from what was heard last.
    deaf: AtomicBool,
    /// Its sound's output is back, and the reader has been asked for what is heard from here on.
    returns: AtomicBool,
    /// A film of sound alone whose track cannot be decoded: over, failed (`cannot_be_heard`).
    /// Forgotten at a seek, which another track chosen comes with.
    soundless: AtomicBool,
    /// Told, under `ends`, each time one of the film's threads ends (`Thread`).
    ends: Mutex<()>,
    ended: Condvar,
    /// The application's word for news ([`Player::on_news`]), and whether it waits for some: it
    /// asked when the next picture is due and could be told no time (`Player::picture_in`), or
    /// whether one is on its way (`Player::picture_due`).
    news: Arc<News>,
}

/// The application's word for news ([`Player::on_news`]), and whether it waits for some -- apart,
/// so that the sound's voice can tell it from the output's call (`Sound::on_drained`) holding
/// nothing else of the film's.
#[derive(Default)]
struct News {
    told: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    wanted: AtomicBool,
}

impl News {
    /// Told, if it waits.
    fn tell(&self) {
        if self.wanted.swap(false, Ordering::AcqRel) {
            if let Some(news) = self.told.lock().unwrap().as_ref() {
                news();
            }
        }
    }
}

impl Shared {
    /// What the application could not have been given a time for has happened -- a picture come,
    /// a move made, the file read to its end, a decoder done, a failure: told, if it waits.
    fn news(&self) {
        self.news.tell();
    }

    /// Whether the film's sound is being heard: a track playing, into an output that is there.
    /// Without, nothing is waited for to be heard and nothing of the sound is read.
    fn heard(&self) -> bool {
        self.sound.as_ref().is_some_and(|s| s.alive()) && self.audio_stream.load(Ordering::Relaxed) != NO_STREAM
    }
}

/// How long the pictures may wait for a sound that is not coming before the wall keeps time.
const UNHEARD: Duration = Duration::from_millis(500);

const NO_STREAM: u64 = u64::MAX;

/// When FFmpeg's own reading -- its HTTP, HLS, anything not fetched by `fetch` -- is to give
/// up: the film closed, or opening it taking too long. Without it a server that never answers
/// kept "Opening..." on screen for ever, and the reading thread waiting on it.
#[derive(Default)]
struct Interrupt {
    stop: AtomicBool,
    deadline: Mutex<Option<Instant>>,
}

/// How long opening a film may take, its index fetched and its streams looked at.
const OPENING: Duration = Duration::from_secs(30);
/// How long a read of FFmpeg's own network protocols may wait for a byte, in microseconds.
const NETWORK_WAIT: &str = "20000000";

unsafe extern "C" fn interrupted(opaque: *mut c_void) -> c_int {
    let interrupt = &*(opaque as *const Interrupt);
    let late = interrupt.deadline.lock().unwrap().is_some_and(|deadline| Instant::now() >= deadline);
    (interrupt.stop.load(Ordering::Relaxed) || late) as c_int
}

/// Where a film's sound is to go.
#[derive(Clone, Copy)]
enum Heard {
    /// Into the room, or the machine's own output.
    Out,
    /// Nowhere: as where there is no output to open.
    #[cfg(test)]
    Nowhere,
    /// Into a voice whose output nothing pulls from: a test's, that hears it by hand.
    #[cfg(test)]
    Unpulled,
    /// Into a PipeWire of a test's own.
    #[cfg(all(test, target_os = "linux"))]
    MadeUp,
}

#[cfg(all(test, target_os = "linux"))]
thread_local! {
    /// The connection to it, for a film opened here.
    static OVER: std::cell::RefCell<Option<Arc<spatiand_pipewire::Client>>> = const { std::cell::RefCell::new(None) };
}

/// A film being played.
pub struct Player {
    shared: Arc<Shared>,
    info: Info,
    threads: Vec<Thread>,
    /// The picture on show, kept so it can be drawn again.
    showing: Option<Arc<Picture>>,
    /// How much later than its sound a picture is shown, in seconds: for a film whose two
    /// were put together out of step.
    lip: f64,
    /// While the platform's decoder makes the pictures: its stream and start, and its thread
    /// (an index into `threads`), for going over to software if it hangs.
    hardware: Option<(Stream, f64, usize)>,
    /// A film on a web server, being fetched.
    remote: Option<crate::fetch::Remote>,
    /// What FFmpeg's own reading is told to give up by.
    interrupt: Arc<Interrupt>,
}

/// What is opened, and closed when the last of the film's threads that read of it has ended.
///
/// Its reader, which reads on in it, and each decoder, which goes by what it says of a stream as it
/// begins, and when another track is chosen. The reader used to close it as it ended: where a film was
/// closed as soon as it was open and the decoder was later to begin than the reader to end, the
/// program went down (2026-12-23).
struct Source {
    format: *mut ffi::AVFormatContext,
    video_stream: Option<usize>,
    start: f64,
    /// What `format` reads through, where it is not FFmpeg's own: freed after it.
    _io: Option<crate::fetch::Io>,
    /// What `format`'s interrupt callback reads, kept for as long as `format` is.
    _interrupt: Arc<Interrupt>,
}
// Only the reader reads on in it, and what it says of its streams is not changed by that.
unsafe impl Send for Source {}
unsafe impl Sync for Source {}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe { ffi::avformat_close_input(&mut self.format) };
    }
}

/// A stream of what is opened, which is not closed while anybody has this.
#[derive(Clone)]
struct Stream {
    of: *mut ffi::AVStream,
    _source: Arc<Source>,
}
unsafe impl Send for Stream {}

struct Decoder {
    context: *mut ffi::AVCodecContext,
    time_base: f64,
    /// Where Android's decoder draws its pictures (`crate::mediacodec`), freed after the codec.
    #[cfg(target_os = "android")]
    reader: Option<Arc<crate::mediacodec::Reader>>,
}
unsafe impl Send for Decoder {}
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { ffi::avcodec_free_context(&mut self.context) };
    }
}

/// The picture format the platform's decoder hands back, which `get_format` looks for.
#[cfg(target_os = "macos")]
const HARDWARE: Option<(ffi::AVHWDeviceType, ffi::AVPixelFormat, &str)> =
    Some((ffi::AV_HWDEVICE_TYPE_VIDEOTOOLBOX, ffi::AV_PIX_FMT_VIDEOTOOLBOX, "VideoToolbox"));
#[cfg(target_os = "linux")]
const HARDWARE: Option<(ffi::AVHWDeviceType, ffi::AVPixelFormat, &str)> = Some((ffi::AV_HWDEVICE_TYPE_VAAPI, ffi::AV_PIX_FMT_VAAPI, "VAAPI"));
// MediaCodec, through FFmpeg's decoders of that name, drawing into an AImageReader's hardware
// buffers (`crate::mediacodec`).
#[cfg(target_os = "android")]
const HARDWARE: Option<(ffi::AVHWDeviceType, ffi::AVPixelFormat, &str)> =
    Some((ffi::AV_HWDEVICE_TYPE_MEDIACODEC, ffi::AV_PIX_FMT_MEDIACODEC, "MediaCodec"));
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]
const HARDWARE: Option<(ffi::AVHWDeviceType, ffi::AVPixelFormat, &str)> = None;

unsafe extern "C" fn choose_format(_context: *mut ffi::AVCodecContext, offered: *const ffi::AVPixelFormat) -> ffi::AVPixelFormat {
    let mut at = offered;
    if let Some((_, wanted, _)) = HARDWARE {
        while *at != ffi::AV_PIX_FMT_NONE {
            if *at == wanted {
                return wanted;
            }
            at = at.add(1);
        }
    }
    // The decoder's own first choice, which for one with no hardware behind it is software.
    *offered
}

/// Android's decoder for the stream, where the phone has one in hardware: FFmpeg's MediaCodec
/// decoder of the codec's name, and the reader it is to draw into.
#[cfg(target_os = "android")]
unsafe fn android_decoder(stream: *mut ffi::AVStream) -> Option<(*const ffi::AVCodec, Arc<crate::mediacodec::Reader>)> {
    let parameters = (*stream).codecpar;
    let name = text(ffi::avcodec_get_name((*parameters).codec_id))?;
    let (decoder, mime) = crate::mediacodec::decoder_for(&name)?;
    if !crate::mediacodec::hardware_decodes(mime) {
        log::info!("this phone has no hardware decoder for {name}");
        return None;
    }
    let named = CString::new(decoder).ok()?;
    let codec = ffi::avcodec_find_decoder_by_name(named.as_ptr());
    if codec.is_null() {
        log::warn!("FFmpeg was built without {decoder}");
        return None;
    }
    let size = ((*parameters).width.max(0) as u32, (*parameters).height.max(0) as u32);
    match crate::mediacodec::Reader::new(size) {
        Ok(reader) => Some((codec, reader)),
        Err(e) => {
            log::warn!("{e}");
            None
        }
    }
}

/// The decoder a film's stream of this codec is played with: the one FFmpeg names first for it,
/// **but for AV1 FFmpeg's own, "av1"**, which decodes only on the hardware. Spatiand's FFmpeg
/// carries dav1d for AV1 still pictures (2026-12-03) and names it first; a film in AV1 is not
/// decoded on the processor (the owner's choice, 2026-10-22), so it is not asked for by its
/// codec. A still picture -- [`still`](crate::still), a [`cover`](crate::cover) -- is.
pub(crate) unsafe fn film_decoder(id: ffi::AVCodecID) -> *const ffi::AVCodec {
    if id == ffi::AV_CODEC_ID_AV1 {
        return ffi::avcodec_find_decoder_by_name(c"av1".as_ptr());
    }
    ffi::avcodec_find_decoder(id)
}

/// A sound track's decoder, for a voice of so many channels: the one that hears its objects, where
/// it has them and the voice has a place for what is overhead (`crate::objects`).
unsafe fn open_sound(stream: *mut ffi::AVStream, channels: c_int) -> Result<(Decoder, bool), String> {
    if let (true, Some(codec)) = (channels == crate::objects::CHANNELS as c_int, crate::objects::decoder((*stream).codecpar)) {
        match open_decoder_named(stream, false, Some(codec)) {
            Ok(opened) => {
                log::info!("the track's objects are heard: 7.1.4, through Spatiand-sound");
                return Ok(opened);
            }
            Err(e) => log::warn!("the track's objects are not heard, only its channels: {e}"),
        }
    }
    open_decoder_named(stream, false, crate::objects::own((*stream).codecpar))
}

unsafe fn open_decoder(stream: *mut ffi::AVStream, hardware: bool) -> Result<(Decoder, bool), String> {
    open_decoder_named(stream, hardware, None)
}

/// With the decoder that is named, or the one for the stream's codec.
unsafe fn open_decoder_named(stream: *mut ffi::AVStream, hardware: bool, named: Option<*const ffi::AVCodec>) -> Result<(Decoder, bool), String> {
    let parameters = (*stream).codecpar;
    // A song's cover is a picture, and is decoded as its tile is; anything else is played.
    let cover = (*stream).disposition & ffi::AV_DISPOSITION_ATTACHED_PIC as c_int != 0;
    let find = |id| if let Some(named) = named { named } else if cover { ffi::avcodec_find_decoder(id) } else { film_decoder(id) };
    // On Android the hardware is a decoder of its own, not a mode of FFmpeg's.
    #[cfg(target_os = "android")]
    let android = if hardware && (*parameters).codec_type == ffi::AVMEDIA_TYPE_VIDEO { android_decoder(stream) } else { None };
    #[cfg(target_os = "android")]
    let codec = android.as_ref().map_or_else(|| find((*parameters).codec_id), |(codec, _)| *codec);
    #[cfg(not(target_os = "android"))]
    let codec = find((*parameters).codec_id);
    if codec.is_null() {
        return Err("FFmpeg has no decoder for this".into());
    }
    let mut context = ffi::avcodec_alloc_context3(codec);
    ffi::avcodec_parameters_to_context(context, parameters);
    (*context).pkt_timebase = (*stream).time_base;
    let mut on_gpu = false;
    #[cfg(target_os = "android")]
    let mut reader = None;
    #[cfg(target_os = "android")]
    if let Some((_, drawn_into)) = android {
        // A device whose window is the reader's: FFmpeg's own would have none, and the pictures
        // would be copied out of the codec.
        match crate::mediacodec::device(&drawn_into) {
            Ok(device) => {
                (*context).hw_device_ctx = device;
                (*context).get_format = Some(choose_format);
                on_gpu = true;
                reader = Some(drawn_into);
            }
            Err(e) => {
                ffi::avcodec_free_context(&mut context);
                return Err(e);
            }
        }
    }
    // Every codec the GPU decodes, on Linux too (the owner: video is decoded by the hardware,
    // whichever way). From 2026-10-13 to 11-17 Linux gave only H.264 to VA-API: an HEVC stream
    // (a Mac's VideoToolbox's, raw) hung the decoder of deepmagpie's GPU (Radeon 8060S, VCN 5)
    // and the kernel reset the GPU. That was never seen on the Deck, whose room decodes hosts'
    // HEVC on VA-API every day; on 11-17 the Deck decoded that same stream, HEVC 8 and 10 bit
    // (4K too), VP9 and AV1 through this player, with its kernel's log clean
    // (docs/spatiand-apps.md). `SPATIAND_MEDIA_HARDWARE=0` still decodes everything in software.
    if let (true, Some((kind, _, _))) = (hardware && !cfg!(target_os = "android") && (*parameters).codec_type == ffi::AVMEDIA_TYPE_VIDEO, HARDWARE) {
        let mut device = ptr::null_mut();
        if ffi::av_hwdevice_ctx_create(&mut device, kind, ptr::null(), ptr::null_mut(), 0) >= 0 {
            (*context).hw_device_ctx = device;
            (*context).get_format = Some(choose_format);
            // Room in the decoder's pool for the pictures held outside it: those waiting to be
            // shown, the one on show and the one the screen lets go of, as the room's own decoder
            // keeps room (spatiand-video). Without it VA-API's pool is only the codec's
            // references, and the held pictures take surfaces it needs.
            (*context).extra_hw_frames = PICTURES_HELD;
            on_gpu = true;
        }
    }
    if !on_gpu {
        // As many threads as there are cores: a software 4K decode needs all of them.
        (*context).thread_count = 0;
    }
    let opened = ffi::avcodec_open2(context, codec, ptr::null_mut());
    if opened < 0 {
        ffi::avcodec_free_context(&mut context);
        return Err(format!("the decoder would not open: {}", error_text(opened)));
    }
    let time_base = (*stream).time_base;
    Ok((
        Decoder {
            context,
            time_base: time_base.num as f64 / time_base.den.max(1) as f64,
            #[cfg(target_os = "android")]
            reader,
        },
        on_gpu,
    ))
}

unsafe fn text(value: *const std::ffi::c_char) -> Option<String> {
    (!value.is_null()).then(|| CStr::from_ptr(value).to_string_lossy().into_owned())
}

unsafe fn tag(dictionary: *mut ffi::AVDictionary, key: &CStr) -> Option<String> {
    let entry = ffi::av_dict_get(dictionary, key.as_ptr(), ptr::null(), 0);
    if entry.is_null() {
        None
    } else {
        text((*entry).value)
    }
}

/// What the container says about eyes and spheres.
unsafe fn read_hints(stream: *mut ffi::AVStream) -> (ContainerHints, bool) {
    let parameters = (*stream).codecpar;
    let mut hints = ContainerHints {
        frame_width: (*parameters).width.max(0) as u32,
        frame_height: (*parameters).height.max(0) as u32,
        ..ContainerHints::default()
    };
    let mut swapped = false;
    let side = |kind| ffi::av_packet_side_data_get((*parameters).coded_side_data, (*parameters).nb_coded_side_data, kind);
    let stereo = side(ffi::AV_PKT_DATA_STEREO3D);
    if !stereo.is_null() && !(*stereo).data.is_null() {
        let stereo = (*stereo).data as *const ffi::AVStereo3D;
        hints.stereo = ContainerStereo::from_ffmpeg((*stereo).type_ as u32);
        swapped = (*stereo).flags & ffi::AV_STEREO3D_FLAG_INVERT as c_int != 0;
    }
    let sphere = side(ffi::AV_PKT_DATA_SPHERICAL);
    if !sphere.is_null() && !(*sphere).data.is_null() {
        let sphere = (*sphere).data as *const ffi::AVSphericalMapping;
        hints.has_projection_data = true;
        // A whole sphere cut down by its bounds to the front half is how a VR180 file says
        // what it is: a tile whose left and right bounds each take a quarter of the turn.
        let projection = (*sphere).projection as u32;
        let quarter = u32::MAX / 4;
        hints.projection_is_half = projection == ffi::AV_SPHERICAL_HALF_EQUIRECTANGULAR as u32
            || (projection == ffi::AV_SPHERICAL_EQUIRECTANGULAR_TILE as u32
                && (*sphere).bound_left >= quarter / 2
                && (*sphere).bound_right >= quarter / 2);
    }
    (hints, swapped)
}

impl Player {
    /// Open a file or anything else FFmpeg can read by name, and start it playing.
    pub fn open(url: &str) -> Result<Player, String> {
        Player::open_with(url, &[])
    }

    /// As [`Player::open`], with what FFmpeg is to be told about how to fetch it: `headers`
    /// for a server that wants a cookie with every request, say.
    pub fn open_with(url: &str, options: &[(String, String)]) -> Result<Player, String> {
        let name = CString::new(url).map_err(|_| "a name with a nul in it".to_string())?;
        Player::open_named(name, url, options, Heard::Out)
    }

    /// A file on this machine by the system's own name for it: one whose name is not UTF-8 (an
    /// old camera card's, a copied disc's) is opened as it is, where its name made text with
    /// replacement marks would be the name of nothing.
    pub fn open_file(path: &std::path::Path) -> Result<Player, String> {
        #[cfg(unix)]
        let name = {
            use std::os::unix::ffi::OsStrExt;
            CString::new(path.as_os_str().as_bytes())
        };
        #[cfg(not(unix))]
        let name = CString::new(path.to_string_lossy().into_owned());
        let name = name.map_err(|_| "a name with a nul in it".to_string())?;
        Player::open_named(name, &path.display().to_string(), &[], Heard::Out)
    }

    /// Open `name`, called `url` where it is looked at for what it is. Where it is shown -- in
    /// the log, in an error the buddy is told -- it is without what lets its fetcher in
    /// ([`crate::shown`]).
    fn open_named(name: CString, url: &str, options: &[(String, String)], heard: Heard) -> Result<Player, String> {
        spatiand_ffmpeg::usable()?;
        crate::ffmpeg_says();
        crate::trusted_certificates();
        let shown = crate::shown(url);
        // The film's sound is an output of its own.
        let group = &crate::SoundGroup::new();
        unsafe {
            let mut told: *mut ffi::AVDictionary = ptr::null_mut();
            let network = url.starts_with("http://") || url.starts_with("https://");
            // A film on a web server is fetched as a browser fetches one (`fetch`), where it can
            // be; what cannot is left to FFmpeg's own protocols.
            let remote = if network { crate::fetch::Remote::open(url, options) } else { None };
            let io = remote.as_ref().map(|remote| remote.io());
            let interrupt = Arc::new(Interrupt::default());
            *interrupt.deadline.lock().unwrap() = Some(Instant::now() + OPENING);
            let mut format = ffi::avformat_alloc_context();
            (*format).interrupt_callback = ffi::AVIOInterruptCB { callback: Some(interrupted), opaque: Arc::as_ptr(&interrupt) as *mut c_void };
            if let Some(io) = &io {
                (*format).pb = io.context;
                (*format).flags |= ffi::AVFMT_FLAG_CUSTOM_IO as c_int;
            } else {
                let own: &[(&str, &str)] = if network { &[("recv_buffer_size", NETWORK_BUFFER), ("rw_timeout", NETWORK_WAIT)] } else { &[] };
                for (key, value) in own.iter().map(|(k, v)| (k.to_string(), v.to_string())).chain(options.iter().cloned()) {
                    if let (Ok(key), Ok(value)) = (CString::new(key.as_str()), CString::new(value.as_str())) {
                        ffi::av_dict_set(&mut told, key.as_ptr(), value.as_ptr(), 0);
                    }
                }
            }
            // With an FFmpeg that is not Spatiand's own, and so has none of its patches, the way round
            // them stays: for a streaming playlist a connection for each part and not one kept for them
            // all. 9.1 as it was released ends the whole program where the next part cannot be had or is
            // not on a web server (third_party/ffmpeg/patches 0002 and 0003), and this costs a connection
            // every few seconds. Nothing but its playlists' reader knows the word.
            if !spatiand_ffmpeg::PATCHED {
                ffi::av_dict_set(&mut told, c"http_persistent".as_ptr(), c"0".as_ptr(), 0);
            }
            let opened = ffi::avformat_open_input(&mut format, name.as_ptr(), ptr::null(), &mut told);
            ffi::av_dict_free(&mut told);
            let why = |code: c_int| if code == ffi::AVERROR_EXIT { format!("no answer in {} s", OPENING.as_secs()) } else { error_text(code) };
            if opened < 0 {
                return Err(format!("could not open {shown}: {}", why(opened)));
            }
            let found = ffi::avformat_find_stream_info(format, ptr::null_mut());
            if found < 0 {
                ffi::avformat_close_input(&mut format);
                return Err(format!("could not read {shown}: {}", why(found)));
            }
            // Open: from here a stalled read gives up by `rw_timeout`, or when the film is closed.
            *interrupt.deadline.lock().unwrap() = None;
            let streams = std::slice::from_raw_parts((*format).streams, (*format).nb_streams as usize);
            let best = |kind, related: c_int| {
                let index = ffi::av_find_best_stream(format, kind, -1, related, ptr::null_mut(), 0);
                (index >= 0).then_some(index as usize)
            };
            let mut video_stream = best(ffi::AVMEDIA_TYPE_VIDEO, -1);
            // A file whose only pictures are those it carries of itself -- a song -- plays with
            // the cover a library shows it by (`cover`): its front cover, not whichever of a
            // front and a back FFmpeg would take, nor Matroska's landscape or small one.
            if let Some(index) = video_stream.filter(|&index| (*streams[index]).disposition & ffi::AV_DISPOSITION_ATTACHED_PIC as c_int != 0) {
                video_stream = crate::cover::chosen(format).or(Some(index));
            }
            let audio_stream = best(ffi::AVMEDIA_TYPE_AUDIO, video_stream.map_or(-1, |v| v as c_int));
            // The pictures' decoder: the platform's, or software's. Where neither will decode
            // them, the sound is still played if there is any; and if not, the file is closed.
            let mut pictures_decoder = None;
            if let Some(index) = video_stream {
                let stream = streams[index];
                // A song's cover is one picture, not a film, and is decoded in software as its
                // tile is (`cover`): AMD's VCN refused a 4:4:4 JPEG cover ("Unsupported sampling
                // factor"), and the song showed none while it played.
                let cover = (*stream).disposition & ffi::AV_DISPOSITION_ATTACHED_PIC as c_int != 0;
                let wanted = std::env::var("SPATIAND_MEDIA_HARDWARE").as_deref() != Ok("0") && !cover;
                let opened = open_decoder(stream, wanted).or_else(|e| {
                    log::warn!("{e}; trying without the platform's decoder");
                    open_decoder(stream, false)
                });
                match opened {
                    Ok(decoder) => pictures_decoder = Some(decoder),
                    Err(e) if audio_stream.is_none() => {
                        ffi::avformat_close_input(&mut format);
                        return Err(format!("{shown}: its pictures cannot be decoded: {e}"));
                    }
                    Err(e) => {
                        log::warn!("{shown}: its pictures cannot be decoded ({e}); its sound is played alone");
                        video_stream = None;
                    }
                }
            }

            let mut info = Info::default();
            let start = if (*format).start_time != ffi::AV_NOPTS_VALUE { (*format).start_time as f64 / ffi::AV_TIME_BASE as f64 } else { 0.0 };
            if (*format).duration != ffi::AV_NOPTS_VALUE {
                info.duration = (*format).duration as f64 / ffi::AV_TIME_BASE as f64;
            }
            if let Some(remote) = &remote {
                // How far ahead to fetch is in the film's seconds, so its pace is wanted.
                let rate = if (*format).bit_rate > 0 { (*format).bit_rate as f64 / 8.0 } else { remote.size() as f64 / info.duration };
                remote.set_rate(rate);
            }
            // A test's voice is heard as the room hears one.
            let overhead = !matches!(heard, Heard::Out) || crate::sound::overhead_is_heard();
            for (index, stream) in streams.iter().enumerate() {
                let parameters = (**stream).codecpar;
                if (*parameters).codec_type == ffi::AVMEDIA_TYPE_SUBTITLE {
                    info.subtitles.push(Track {
                        stream: index,
                        codec: text(ffi::avcodec_get_name((*parameters).codec_id)).unwrap_or_default(),
                        profile: None,
                        channels: 0,
                        heard: 0,
                        language: tag((**stream).metadata, c"language"),
                        title: tag((**stream).metadata, c"title"),
                    });
                }
                if (*parameters).codec_type != ffi::AVMEDIA_TYPE_AUDIO {
                    continue;
                }
                let profile = ffi::avcodec_profile_name((*parameters).codec_id, (*parameters).profile);
                if Some(index) == audio_stream {
                    info.audio_playing = Some(info.audio.len());
                }
                info.audio.push(Track {
                    stream: index,
                    codec: text(ffi::avcodec_get_name((*parameters).codec_id)).unwrap_or_default(),
                    profile: text(profile),
                    channels: (*parameters).ch_layout.nb_channels.max(0) as u16,
                    heard: if overhead { crate::objects::channels(parameters) } else { (*parameters).ch_layout.nb_channels.max(0) as u16 },
                    language: tag((**stream).metadata, c"language"),
                    title: tag((**stream).metadata, c"title"),
                });
            }

            let wanted = info.audio_playing.and_then(|index| info.audio.get(index)).map_or(2, |track| track.heard);
            let opened = |wanted| match heard {
                Heard::Out => Sound::open_in(group, wanted),
                #[cfg(test)]
                Heard::Nowhere => Err("asked for none".to_string()),
                #[cfg(test)]
                Heard::Unpulled => Ok(Sound::unpulled(wanted)),
                #[cfg(all(test, target_os = "linux"))]
                Heard::MadeUp => Ok(Sound::over(wanted, OVER.with_borrow(|client| client.clone()).expect("a connection"))),
            };
            let sound = audio_stream.and_then(|_| opened(wanted).map_err(|e| log::warn!("no sound: {e}")).ok()).map(Arc::new);
            let shared = Arc::new(Shared {
                stop: AtomicBool::new(false),
                paused: AtomicBool::new(false),
                serial: AtomicU64::new(0),
                video: Queue::default(),
                audio: Queue::default(),
                pictures: Mutex::new(VecDeque::new()),
                room: Condvar::new(),
                reader: Bell::default(),
                sound: sound.filter(|_| audio_stream.is_some()),
                wall: Mutex::new(Wall { time: 0.0, since: Instant::now() }),
                seek: Mutex::new(None),
                target: Mutex::new((0.0, false)),
                audio_stream: AtomicU64::new(audio_stream.map_or(NO_STREAM, |s| s as u64)),
                speed: std::sync::atomic::AtomicU32::new(1f32.to_bits()),
                subtitle_stream: AtomicU64::new(NO_STREAM),
                subtitle: Queue::default(),
                cues: Mutex::new(Vec::new()),
                read_out: AtomicBool::new(false),
                video_out: AtomicBool::new(video_stream.is_none()),
                audio_out: AtomicBool::new(audio_stream.is_none()),
                video_generation: AtomicU64::new(0),
                video_alive: Mutex::new(Instant::now()),
                counted: AtomicBool::new(false),
                length: AtomicU64::new(0),
                length_guessed: AtomicBool::new(false),
                fixed: AtomicBool::new(false),
                asked: AtomicU64::new(0),
                moved: AtomicU64::new(0),
                container_rate: video_stream.map_or((0, 0), |index| {
                    let rate = (*streams[index]).avg_frame_rate;
                    (rate.num, rate.den)
                }),
                unheard: Mutex::new(None),
                walled: AtomicU64::new(0),
                failed: Mutex::new(None),
                pictured: video_stream.is_some_and(|index| (*streams[index]).disposition & ffi::AV_DISPOSITION_ATTACHED_PIC as c_int == 0),
                deaf: AtomicBool::new(false),
                returns: AtomicBool::new(false),
                soundless: AtomicBool::new(false),
                ends: Mutex::new(()),
                ended: Condvar::new(),
                news: Arc::default(),
            });
            // The output taking the last of the sound is news: the film's end waits for it.
            if let Some(sound) = shared.sound.as_ref() {
                let news = shared.news.clone();
                sound.on_drained(move || news.tell());
            }

            let source = Arc::new(Source { format, video_stream, start, _io: io, _interrupt: interrupt.clone() });
            let held = |stream: &*mut ffi::AVStream| Stream { of: *stream, _source: source.clone() };
            let mut threads = Vec::new();
            let mut hardware = None;
            if let (Some(index), Some((decoder, on_gpu))) = (video_stream, pictures_decoder) {
                let stream = streams[index];
                let parameters = (*stream).codecpar;
                info.width = (*parameters).width.max(0) as u32;
                info.height = (*parameters).height.max(0) as u32;
                info.video_codec = text(ffi::avcodec_get_name((*parameters).codec_id)).unwrap_or_default();
                let sample = ffi::av_guess_sample_aspect_ratio(format, stream, ptr::null_mut());
                info.sample_aspect = if sample.num > 0 && sample.den > 0 { sample.num as f64 / sample.den as f64 } else { 1.0 };
                let rate = ffi::av_guess_frame_rate(format, stream, ptr::null_mut());
                info.frame_rate = if rate.den > 0 { rate.num as f64 / rate.den as f64 } else { 0.0 };
                // A container that keeps no times has no rate of its own to guess from: the
                // codec's statement, or what such a stream is taken to be (`timing`).
                if !(*format).iformat.is_null() && (*(*format).iformat).flags & ffi::AVFMT_NOTIMESTAMPS as c_int != 0 {
                    let stated = (*parameters).framerate;
                    info.frame_rate = timing::frame_rate(&[(stated.num, stated.den), shared.container_rate]);
                }
                (info.hints, info.eyes_swapped) = read_hints(stream);
                info.upright = crate::still::Upright::of(crate::still::side_matrix((*parameters).coded_side_data, (*parameters).nb_coded_side_data));
                info.hardware = HARDWARE.filter(|_| on_gpu).map(|(_, _, name)| name);
                let stream = held(&stream);
                if on_gpu {
                    hardware = Some((stream.clone(), start, threads.len()));
                }
                let shared = shared.clone();
                threads.push(spawn("pictures", shared.clone(), move || decode_pictures(decoder, stream, on_gpu, start, shared, 0)));
            }
            // Every sound stream gets a decoder when it is chosen, not before: see `decode_sound`.
            if audio_stream.is_some() && shared.sound.is_some() {
                let streams: Vec<Stream> = streams.iter().map(held).collect();
                let shared = shared.clone();
                threads.push(spawn("sound", shared.clone(), move || decode_sound(streams, start, shared)));
            }
            if !info.subtitles.is_empty() {
                let streams: Vec<Stream> = streams.iter().map(held).collect();
                let shared = shared.clone();
                let frame = (info.width, info.height);
                threads.push(spawn("words", shared.clone(), move || decode_words(streams, start, frame, shared)));
            }
            {
                let shared = shared.clone();
                threads.push(spawn("reader", shared.clone(), move || read(source, shared)));
            }
            log::info!(
                "playing {shown}: {}x{} {} at {:.2} a second, {:.0} s, {}",
                info.width,
                info.height,
                info.video_codec,
                info.frame_rate,
                info.duration,
                info.hardware.unwrap_or("decoded in software"),
            );
            Ok(Player { shared, info, threads, showing: None, lip: 0.0, hardware, remote, interrupt })
        }
    }

    pub fn info(&self) -> &Info {
        &self.info
    }

    /// What the reader has learnt of the length of a film whose file keeps no times, taken up.
    fn learn_length(&mut self) {
        let length = f64::from_bits(self.shared.length.load(Ordering::Relaxed));
        if length > 0.0 {
            self.info.duration = length;
            self.info.duration_guessed = self.shared.length_guessed.load(Ordering::Relaxed);
        }
    }

    pub fn paused(&self) -> bool {
        self.shared.paused.load(Ordering::Relaxed)
    }

    pub fn set_paused(&mut self, paused: bool) {
        let now = self.position();
        if self.shared.paused.swap(paused, Ordering::Relaxed) == paused {
            return;
        }
        *self.shared.wall.lock().unwrap() = Wall { time: now, since: Instant::now() };
        if let Some(sound) = self.shared.sound.as_ref() {
            sound.set_paused(paused);
        }
        // Paused, less is read ahead; played on, more: the reader looks again.
        self.shared.reader.ring();
    }

    /// Where the film is, in seconds.
    pub fn position(&self) -> f64 {
        let shared = &self.shared;
        let (target, shown) = *shared.target.lock().unwrap();
        // Just after a seek the clocks still tell the old time: until something from after it
        // has been seen or heard, the film is where it was asked to go.
        // And until the reader has made the move -- on a server, as long as a read takes -- the
        // sound's clock still answers for the old place, by the old number.
        if shared.moved.load(Ordering::Relaxed) != shared.asked.load(Ordering::Relaxed) {
            return target;
        }
        // Sound that has nowhere to go any more keeps no time: the wall does.
        let sound = shared.sound.as_ref().filter(|s| s.alive());
        if sound.is_some() {
            shared.deaf.store(false, Ordering::Relaxed);
        }
        let serial = shared.serial.load(Ordering::Relaxed);
        // Gone while it played: the wall goes on from what was heard last.
        if let Some(gone) = shared.sound.as_ref().filter(|s| !s.alive()) {
            if !shared.deaf.swap(true, Ordering::Relaxed) {
                if let Some(last) = gone.time(serial) {
                    *shared.wall.lock().unwrap() = Wall { time: last, since: Instant::now() };
                }
            }
        }
        let position = match sound.and_then(|sound| sound.time(serial)) {
            // Starved -- nothing of the sound waiting to be heard, none read, nothing being read
            // and its track not over: a server that has stopped giving the film -- the film is
            // where the last sound given out ends, and goes on when more comes. The sound's clock
            // runs on regardless (at the end of a track shorter than its pictures, that is what
            // keeps the pictures coming), and ran on through a stall: the place kept for the
            // buddy was the stall's length past what they had heard.
            Some(heard) if self.starved() => heard.min(sound.and_then(|sound| sound.heard_through(serial)).unwrap_or(heard)),
            Some(heard) => heard,
            None if sound.is_some() && !shared.audio_out.load(Ordering::Relaxed) && !self.unheard(serial, target) => target,
            None => {
                let wall = shared.wall.lock().unwrap();
                // Waiting for the first picture after a move, where there are pictures to wait
                // for: a file of sound alone with no sound to keep its time -- no output, or the
                // output gone -- stood still at the place it was moved to, for good.
                if shared.paused.load(Ordering::Relaxed) || (!shown && shared.pictured) {
                    wall.time
                } else {
                    wall.time + wall.since.elapsed().as_secs_f64() * f32::from_bits(shared.speed.load(Ordering::Relaxed)) as f64
                }
            }
        };
        // Never past the end -- where the end is known: one only guessed at may be short of it.
        let position = position.clamp(0.0, if self.info.duration > 0.0 && !self.info.duration_guessed { self.info.duration } else { f64::MAX });
        // It has somewhere to go again: heard once it is read from where the wall has the film.
        if sound.is_none() && shared.sound.as_ref().is_some_and(|s| s.is_back()) && !shared.returns.swap(true, Ordering::Relaxed) {
            self.go(position, position);
        }
        position
    }

    /// Whether the sound is starved: none waiting to be heard, no packet of it or of the
    /// pictures in hand, the file not read to its end and the track not over -- what is wanted
    /// is not arriving. Not a track with a gap in it: the pictures' packets are read on then.
    fn starved(&self) -> bool {
        let shared = &self.shared;
        shared.sound.as_ref().is_some_and(|s| s.empty())
            && shared.audio.len() == 0
            && shared.video.len() == 0
            && !shared.read_out.load(Ordering::Relaxed)
            && !shared.audio_out.load(Ordering::Relaxed)
    }

    /// Whether the sound being waited for since the seek numbered `serial` is not coming: none
    /// heard, none waiting to be, none read, and the pictures waiting for it with no room for
    /// more -- so the reader, its queue of pictures full, reads nothing more either. A track
    /// that starts late, or has a long gap, or ended before the pictures (a seek into the
    /// tail), stood the film at its first picture for good. Once so, the wall keeps the time
    /// until something is heard.
    fn unheard(&self, serial: u64, target: f64) -> bool {
        let shared = &self.shared;
        if shared.walled.load(Ordering::Relaxed) == serial + 1 {
            return true;
        }
        let stalled = shared.sound.as_ref().is_some_and(|s| s.empty())
            && shared.audio.len() == 0
            && (shared.pictures.lock().unwrap().len() >= PICTURES_AHEAD || shared.read_out.load(Ordering::Relaxed));
        let mut unheard = shared.unheard.lock().unwrap();
        if !stalled {
            *unheard = None;
            return false;
        }
        if unheard.get_or_insert_with(Instant::now).elapsed() < UNHEARD {
            return false;
        }
        log::info!("no sound has come since the move to {target:.1} s: the film keeps time by the wall until some does");
        *unheard = None;
        shared.walled.store(serial + 1, Ordering::Relaxed);
        *shared.wall.lock().unwrap() = Wall { time: target, since: Instant::now() };
        true
    }

    pub fn seek(&mut self, seconds: f64) {
        self.seek_reading_from(seconds, 0.0);
    }

    /// Move to `seconds`, the reader going `before` seconds further back: what is read between
    /// is decoded and not shown or heard, but a subtitle from there is had.
    fn seek_reading_from(&mut self, seconds: f64, before: f64) {
        self.learn_length();
        // A stream with no times and nowhere to jump to plays on as it is.
        if self.shared.fixed.load(Ordering::Relaxed) || !seconds.is_finite() {
            return;
        }
        // No further than the end, where the end is known. Where it is not (a stream still
        // being made, a file with no times not yet read far enough to judge) the reader is
        // asked for what was asked for: held to nought, as this was, a track chosen or ten
        // seconds skipped started such a film again from its beginning.
        let most = if self.info.duration > 0.0 { (self.info.duration - 0.25).max(0.0) } else { f64::MAX };
        let seconds = seconds.clamp(0.0, most);
        self.go(seconds, (seconds - before).max(0.0));
    }

    /// To `seconds`, read from `from` on.
    fn go(&self, seconds: f64, from: f64) {
        if self.shared.fixed.load(Ordering::Relaxed) {
            return play_on(&self.shared);
        }
        *self.shared.target.lock().unwrap() = (seconds, false);
        *self.shared.wall.lock().unwrap() = Wall { time: seconds, since: Instant::now() };
        let mut seek = self.shared.seek.lock().unwrap();
        self.shared.asked.fetch_add(1, Ordering::Relaxed);
        *seek = Some(from);
        drop(seek);
        self.shared.reader.ring();
    }

    /// Play another of the file's sound tracks, by its place in [`Info::audio`].
    pub fn set_audio(&mut self, index: usize) {
        let Some(track) = self.info.audio.get(index).cloned() else { return };
        // From where the film is -- asked before its voice is made again, which has heard nothing.
        let now = self.position();
        // Its own channels, where it has others than the track before.
        if let Some(sound) = self.shared.sound.as_ref() {
            if let Err(e) = sound.reshape(track.heard) {
                log::warn!("the track's sound would not open with its {} channels: {e}", track.heard);
            }
        }
        self.info.audio_playing = Some(index);
        self.shared.audio_stream.store(track.stream as u64, Ordering::Relaxed);
        // The new track's packets from there on are what is wanted.
        self.seek(now);
    }

    /// Show one of the file's subtitle tracks, by its place in [`Info::subtitles`], or none.
    pub fn set_subtitle(&mut self, index: Option<usize>) {
        let stream = index.and_then(|i| self.info.subtitles.get(i)).map_or(NO_STREAM, |track| track.stream as u64);
        self.info.subtitle_showing = index.filter(|_| stream != NO_STREAM);
        self.shared.subtitle_stream.store(stream, Ordering::Relaxed);
        self.shared.cues.lock().unwrap().clear();
        if stream != NO_STREAM {
            // From where the film is, so that what is being said now is on show now and not
            // from the next line on: the reader goes back a little for the line begun before
            // now, and the film stays where it is. Moved back with it, the film played its last
            // four seconds again whenever a subtitle track was chosen.
            let now = self.position();
            self.seek_reading_from(now, 4.0);
        }
    }

    /// The subtitles to show at `now` -- where the film is, less however much later the buddy
    /// wants them -- from the file's own track, in the order they began: every one begun and not
    /// ended -- a Blu-ray's subtitle in two pictures is two cues of the same start, and only one
    /// of them was shown. Looked up where the film was alone, "Subtitles later" and "earlier"
    /// did nothing to a film's own tracks.
    pub fn subtitles(&self, now: f64) -> Vec<Arc<Cue>> {
        let cues = self.shared.cues.lock().unwrap();
        let before = cues.partition_point(|cue| cue.start <= now);
        let mut on: Vec<Arc<Cue>> = cues[..before].iter().rev().take(16).filter(|cue| cue.end > now).cloned().collect();
        on.reverse();
        on
    }

    /// When the subtitles [`Player::subtitles`] gives next change after `now`, in the film's
    /// seconds: for an application with no picture in hand to draw them with. One decoded later
    /// is told ([`Player::on_news`]).
    pub fn subtitles_change_after(&self, now: f64) -> Option<f64> {
        crate::subs::change_after(&self.shared.cues.lock().unwrap(), now)
    }

    /// Play faster or slower than the film was made, its sound's pitch staying where it was.
    pub fn set_speed(&mut self, speed: f32) {
        let speed = speed.clamp(0.5, 3.0);
        let now = self.position();
        *self.shared.wall.lock().unwrap() = Wall { time: now, since: Instant::now() };
        self.shared.speed.store(speed.to_bits(), Ordering::Relaxed);
        if let Some(sound) = self.shared.sound.as_ref() {
            sound.set_speed(speed);
        }
    }

    pub fn speed(&self) -> f32 {
        f32::from_bits(self.shared.speed.load(Ordering::Relaxed))
    }

    /// Show pictures this much later than their sound (earlier, if negative).
    pub fn set_lip(&mut self, seconds: f64) {
        self.lip = seconds.clamp(-2.0, 2.0);
    }

    pub fn lip(&self) -> f64 {
        self.lip
    }

    pub fn set_volume(&self, volume: f32) {
        if let Some(sound) = self.shared.sound.as_ref() {
            sound.set_volume(volume);
        }
    }

    /// Why the film stopped before its end, if it did: what could not be read. [`Player::ended`]
    /// is true of it too, once what was read has been played -- but it has not been watched to
    /// the end, and whoever keeps the buddy's place should not be told it has.
    pub fn failed(&self) -> Option<String> {
        let failed = self.shared.failed.lock().unwrap().clone()?;
        // The server's own words, where it was a server that stopped giving the film.
        Some(self.remote.as_ref().and_then(|remote| remote.failure()).unwrap_or(failed))
    }

    /// The film has been played to its end.
    pub fn ended(&self) -> bool {
        let shared = &self.shared;
        // Sound alone, and it cannot be decoded: nothing to play. [`Player::failed`] says why.
        if shared.soundless.load(Ordering::Relaxed) {
            return true;
        }
        // Nothing to see and nothing heard: the wall keeps the time, and the film is over when
        // that reaches its end. Ended when the reader had read it all -- which, the sound having
        // nowhere to go, took no time at all -- a song whose output went played to its end at
        // once, and its source was told so; and with no output from the start it never ended.
        if !shared.pictured && !shared.heard() {
            let moving = shared.seek.lock().unwrap().is_some() || shared.moved.load(Ordering::Relaxed) != shared.asked.load(Ordering::Relaxed);
            let length = self.info.duration;
            return !moving && length > 0.0 && !self.info.duration_guessed && self.position() >= length - 0.05;
        }
        shared.read_out.load(Ordering::Relaxed)
            && shared.video_out.load(Ordering::Relaxed)
            && shared.pictures.lock().unwrap().is_empty()
            && shared.seek.lock().unwrap().is_none()
            && shared.moved.load(Ordering::Relaxed) == shared.asked.load(Ordering::Relaxed)
            && (shared.sound.as_ref().is_none_or(|s| !s.alive()) || shared.audio_out.load(Ordering::Relaxed) && shared.sound.as_ref().is_some_and(|s| s.empty()))
    }

    /// The picture that should be on show now, and whether it is a new one since last asked.
    /// The platform's decoder has been seen to stop for good, deep inside the system, on some
    /// streams (YouTube's fragments, on an Intel Mac's VideoToolbox, 2026-10-18) --
    /// the clock and the sound going on and the picture standing still at the first frame. A
    /// decoder that has had pictures to make and made nothing for a second and a half is left
    /// where it is, and software decodes from where the film is instead.
    fn watch_decoder(&mut self) {
        let Some((stream, start, thread)) = self.hardware.as_ref().map(|(s, st, t)| (s.clone(), *st, *t)) else { return };
        let stuck = self.shared.video_alive.lock().unwrap().elapsed() > Duration::from_millis(1500);
        // A decoder with every picture there is room for made is waiting for room, not stuck,
        // however long ago it last made one: a film paused for a minute is not to be taken
        // from its decoder when it plays on. (It marked itself alive every fiftieth of a second
        // while it waited, waking for nothing else.)
        let waiting = self.shared.pictures.lock().unwrap().len() >= PICTURES_AHEAD;
        if !stuck || waiting || self.shared.video.len() == 0 {
            return;
        }
        log::warn!("the platform's decoder has stopped making pictures; decoding in software from here");
        self.hardware = None;
        let generation = self.shared.video_generation.fetch_add(1, Ordering::Relaxed) + 1;
        // The old decoder, should it come back and wait for room, is let go. (It is inside the
        // platform's decoder, not waiting for a packet: one there would have taken one.)
        drop(self.shared.pictures.lock().unwrap());
        self.shared.room.notify_all();
        // Its thread is not waited for: it may never come back. Told it is not the one, it
        // ends if it does.
        if thread < self.threads.len() {
            drop(self.threads.remove(thread));
        }
        let decoder = match unsafe { open_decoder(stream.of, false) } {
            Ok((decoder, _)) => decoder,
            Err(e) => {
                log::warn!("{e}");
                return;
            }
        };
        self.info.hardware = None;
        *self.shared.video_alive.lock().unwrap() = Instant::now();
        let shared = self.shared.clone();
        self.threads.push(spawn("pictures", shared.clone(), move || decode_pictures(decoder, stream, false, start, shared, generation)));
        // From a key frame: the new decoder knows nothing of what the old one was given.
        let at = self.position();
        self.seek(at);
    }

    /// Whether a picture is on its way that [`Player::picture`] will show whatever the clock says:
    /// the first after a seek, which a paused film shows where it has been moved to. A paused
    /// film is otherwise still, and its application need not wake for it until this has come.
    /// Not for longer than three seconds after the move: a picture that never comes (a move past
    /// the film's last) is not waited for at a frame's pace for ever, and one slower than that is
    /// shown with the next thing that happens.
    ///
    /// While it is, the application is told when the picture comes ([`Player::on_news`]).
    pub fn picture_due(&self) -> bool {
        let shared = &self.shared;
        // Asked for first: a picture that comes while this looks is told of.
        shared.news.wanted.store(true, Ordering::Release);
        let moving = shared.moved.load(Ordering::Relaxed) != shared.asked.load(Ordering::Relaxed);
        let due = shared.pictured && (moving || shared.seek.lock().unwrap().is_some() || !shared.target.lock().unwrap().1);
        let due = due && shared.wall.lock().unwrap().since.elapsed() < Duration::from_secs(3);
        if !due {
            shared.news.wanted.store(false, Ordering::Release);
        }
        due
    }

    /// **Tell the application, with `news`, what it could be given no time for**, so that it need
    /// not look every few milliseconds whether it has come: a picture, where [`Player::picture_in`]
    /// had none in hand to say the time of (the decoder behind, a move on its way, the end) or
    /// [`Player::picture_due`] said one is on its way; and with it a move made, the file read to
    /// its end, a decoder done with what it was given, the sound found not to be decodable --
    /// what [`Player::ended`] and [`Player::over_in`] change with. Once for each such answer, from
    /// the film's own threads; a call that finds nothing new costs a look. SpatiReel woke every 8 ms
    /// for these, 125 times a second for a film of sound alone.
    pub fn on_news(&mut self, news: impl Fn() + Send + Sync + 'static) {
        *self.shared.news.told.lock().unwrap() = Some(Box::new(news));
    }

    /// **How long until the film is over by its own clock**, where nothing more is to come that
    /// would say so: its sound given out to the last of it, heard through ([`Player::ended`] then
    /// waits only for that), or with nothing to see and nothing heard, its length by the wall.
    /// `None` where it is not known yet -- told instead ([`Player::on_news`]) as that changes --
    /// and past the time and not yet over, the output still having the last of the sound: told as
    /// it takes that (`Sound::on_drained`), where it was looked at again every 8 ms until it had
    /// (the review of the one voice, 2026-12-24). Just past the time, so that it has come.
    pub fn over_in(&self) -> Option<Duration> {
        let shared = &self.shared;
        if self.paused() || self.ended() {
            return None;
        }
        let speed = self.speed().max(0.1) as f64;
        let left = |film_seconds: f64| Duration::from_secs_f64((film_seconds / speed).max(0.0)) + Duration::from_millis(1);
        let moving = shared.seek.lock().unwrap().is_some() || shared.moved.load(Ordering::Relaxed) != shared.asked.load(Ordering::Relaxed);
        if moving {
            return None;
        }
        if !shared.pictured && !shared.heard() {
            let length = self.info.duration;
            return (length > 0.0 && !self.info.duration_guessed).then(|| left(length - 0.05 - self.position()));
        }
        // Everything read and decoded, no picture left in hand: only the sound to be heard out.
        let decoded = shared.read_out.load(Ordering::Relaxed) && shared.video_out.load(Ordering::Relaxed) && shared.audio_out.load(Ordering::Relaxed);
        if !decoded || !shared.pictures.lock().unwrap().is_empty() {
            return None;
        }
        let sound = shared.sound.as_ref().filter(|s| s.alive())?;
        let serial = shared.serial.load(Ordering::Relaxed);
        let through = sound.heard_through(serial)?;
        let film_seconds = through - self.position();
        if film_seconds > 0.0 {
            return Some(left(film_seconds));
        }
        // Past it: over once the output has the last of the sound, which tells (asked for first,
        // so that it is told if it takes it while this looks).
        shared.news.wanted.store(true, Ordering::Release);
        if sound.empty() || !sound.alive() {
            shared.news.wanted.store(false, Ordering::Release);
            return Some(Duration::ZERO);
        }
        None
    }

    /// How long until [`Player::picture`] takes a new picture, by the clock it takes them by: the
    /// first of those decoded and waiting -- or, `all`, the last of them, for a film nobody sees
    /// (its windows put away), whose pictures are only taken off the decoder, all at once, to let
    /// it make more and the sound play on. `None` where it cannot be said: paused, a move on its
    /// way or its first picture not yet shown, or none in hand -- the decoder behind, a film of
    /// sound alone, the end.
    ///
    /// An application waits that long rather than looking every few milliseconds whether a
    /// picture is due: SpatiReel looked every 8 ms, 125 times a second for a film of 30 pictures,
    /// on show or put away.
    ///
    /// Playing and `None`, the application is told when there is news ([`Player::on_news`]).
    pub fn picture_in(&self, all: bool) -> Option<Duration> {
        let shared = &self.shared;
        if self.paused() {
            return None;
        }
        // Asked for first: a picture that comes while this looks is told of.
        shared.news.wanted.store(true, Ordering::Release);
        let moving = shared.moved.load(Ordering::Relaxed) != shared.asked.load(Ordering::Relaxed);
        if moving || shared.seek.lock().unwrap().is_some() || !shared.target.lock().unwrap().1 {
            return None;
        }
        // Read before the pictures' lock: the clock takes it itself.
        let now = self.position() - self.lip;
        let serial = shared.serial.load(Ordering::Relaxed);
        let time = {
            let pictures = shared.pictures.lock().unwrap();
            let mut ours = pictures.iter().filter(|p| p.serial == serial);
            if all { ours.last() } else { ours.next() }?.time
        };
        // A time to wait for: nothing to be told.
        shared.news.wanted.store(false, Ordering::Release);
        // As `picture` takes one: within 4 ms of its time.
        let film_seconds = (time - 0.004 - now).max(0.0);
        Some(Duration::from_secs_f64(film_seconds / self.speed().max(0.1) as f64))
    }

    pub fn picture(&mut self) -> (Option<Arc<Picture>>, bool) {
        self.watch_decoder();
        self.learn_length();
        let shared = &self.shared;
        let now = self.position() - self.lip;
        let mut fresh = None;
        let mut taken = false;
        // Until the reader has made a seek asked for, every picture in hand is from before
        // it. One of them at or after where the seek was going (a move backwards) was taken
        // for the first picture after it: the clock was set by it, and the film then ran
        // through everything from where it had gone back to, as fast as it decoded.
        let moving = shared.moved.load(Ordering::Relaxed) != shared.asked.load(Ordering::Relaxed);
        // Read after that: a seek just made has its number by now.
        let serial = shared.serial.load(Ordering::Relaxed);
        if !moving {
            let mut target = shared.target.lock().unwrap();
            let mut pictures = shared.pictures.lock().unwrap();
            while let Some(next) = pictures.front() {
                if next.serial != serial {
                    pictures.pop_front();
                    taken = true;
                    continue;
                }
                // The first picture after a seek is shown whatever the clock says, so that a
                // paused film shows where it has been moved to.
                let first = !target.1 && next.time >= target.0 - 0.001;
                if next.time <= now + 0.004 || first {
                    if first {
                        target.1 = true;
                        // The wall keeps time from here where no sound does (yet).
                        if shared.sound.as_ref().is_none_or(|sound| sound.time(serial).is_none()) {
                            *shared.wall.lock().unwrap() = Wall { time: next.time, since: Instant::now() };
                        }
                    }
                    fresh = pictures.pop_front();
                    taken = true;
                    if first {
                        break;
                    }
                } else {
                    break;
                }
            }
            drop(pictures);
            // Room made (or a stale picture thrown away): the decoder may make another. Not
            // when nothing was taken, so that asking wakes no one for nothing.
            if taken {
                shared.room.notify_all();
            }
        }
        let new = fresh.is_some();
        if let Some(picture) = fresh {
            self.showing = Some(Arc::new(picture));
        }
        (self.showing.clone(), new)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.interrupt.stop.store(true, Ordering::Relaxed);
        // A read waiting on the network gives up at once.
        if let Some(remote) = self.remote.as_ref() {
            remote.close();
        }
        // Each waiting thread is let go: the decoders waiting for room or for a packet, the
        // reader resting. The pictures' lock is taken so the word is not given between the
        // decoder's look at `stop` and its sleep.
        drop(self.shared.pictures.lock().unwrap());
        self.shared.room.notify_all();
        self.shared.video.close();
        self.shared.audio.close();
        self.shared.subtitle.close();
        self.shared.reader.ring();
        if let Some(sound) = self.shared.sound.as_ref() {
            sound.stop();
        }
        // Each is waited for, but not for ever: one inside the platform's decoder may never
        // come back (`watch_decoder`), and a film closing or a program ending must not hang on
        // it. One still out after a second is left to end by itself, told to stop. Each says
        // when it ends (it was looked at every 5 ms).
        let until = Instant::now() + Duration::from_secs(1);
        let mut ends = self.shared.ends.lock().unwrap();
        while self.threads.iter().any(|thread| !thread.done.load(Ordering::SeqCst)) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            ends = self.shared.ended.wait_timeout(ends, left).unwrap().0;
        }
        drop(ends);
        for thread in self.threads.drain(..) {
            if thread.done.load(Ordering::SeqCst) {
                // Its last act was to say so: it has ended, or is about to.
                let _ = thread.handle.join();
            } else {
                log::warn!("a film's {} thread did not stop; it is left behind", thread.handle.thread().name().unwrap_or("?"));
            }
        }
    }
}

/// One of a film's threads, and whether it has ended.
struct Thread {
    handle: JoinHandle<()>,
    done: Arc<AtomicBool>,
}

/// Says, as its thread ends (by returning or by a panic), that it has.
struct Ending(Arc<AtomicBool>, Arc<Shared>);

impl Drop for Ending {
    fn drop(&mut self) {
        let ends = self.1.ends.lock().unwrap_or_else(|e| e.into_inner());
        self.0.store(true, Ordering::SeqCst);
        drop(ends);
        self.1.ended.notify_all();
    }
}

fn spawn(name: &str, shared: Arc<Shared>, run: impl FnOnce() + Send + 'static) -> Thread {
    let done = Arc::new(AtomicBool::new(false));
    let ending = Ending(done.clone(), shared);
    #[cfg(test)]
    let late = tests::LATE.get().filter(|_| name != "reader");
    let handle = std::thread::Builder::new()
        .name(format!("film-{name}"))
        .spawn(move || {
            let _ending = ending;
            #[cfg(test)]
            late.into_iter().for_each(std::thread::sleep);
            run()
        })
        .expect("a thread");
    Thread { handle, done }
}

/// Whether the reader has enough in hand to stop for now: as ffplay has it, when every
/// stream being decoded has its seconds ahead (so neither starves the other), or when what is
/// held is too much whatever it is.
fn enough(shared: &Shared, video: bool) -> bool {
    let (video_q, audio_q) = (&shared.video, &shared.audio);
    if video_q.bytes() + audio_q.bytes() >= PACKETS_AHEAD_BYTES || video_q.crowded() || audio_q.crowded() {
        return true;
    }
    let ahead = if shared.paused.load(Ordering::Relaxed) { SECONDS_AHEAD_PAUSED } else { SECONDS_AHEAD };
    // Sound with nowhere to go is not read: nothing would take it from its queue.
    let has_sound = shared.heard();
    // A stream that has finished needs nothing more.
    let video_done = !video || shared.video_out.load(Ordering::Relaxed) || video_q.seconds() >= ahead;
    let audio_done = !has_sound || shared.audio_out.load(Ordering::Relaxed) || audio_q.seconds() >= ahead;
    video_done && audio_done
}

/// How many packets are passed over after a jump by bytes, looking for a key frame to start
/// from, before whatever comes is taken: a stream that marks none must still play.
const LOOKED_FOR: u32 = 300;

/// The reader's part of a film whose file keeps no times (`crate::timing`).
struct Counted {
    index: timing::Index,
    /// The film's time of the next packet.
    clock: f64,
    /// Packets passed over since a jump, looking for a key frame; none when not looking.
    looking: Option<u32>,
    /// Nothing has been read yet: the first packet starts the film, key frame or not.
    beginning: bool,
    /// The picture stream's unit of time, in seconds.
    unit: f64,
    /// How long a packet lasts that does not say.
    step: f64,
    /// The whole second of the film the length was last told at.
    told: i64,
}

impl Counted {
    /// What is known of the film's length, told to whoever is watching.
    fn tell(&self, shared: &Shared) {
        if let Some((length, guessed)) = self.index.length() {
            shared.length_guessed.store(guessed, Ordering::Relaxed);
            shared.length.store(length.to_bits(), Ordering::Relaxed);
        }
    }
}

/// Everything in hand is from before a seek, wherever it has got to.
fn start_afresh(shared: &Shared, video: bool) {
    shared.serial.fetch_add(1, Ordering::Relaxed);
    shared.video.clear();
    shared.audio.clear();
    shared.subtitle.clear();
    shared.cues.lock().unwrap().clear();
    shared.pictures.lock().unwrap().clear();
    shared.room.notify_all();
    if let Some(sound) = shared.sound.as_ref() {
        sound.clear();
    }
    play_on(shared);
    shared.read_out.store(false, Ordering::Relaxed);
    *shared.failed.lock().unwrap() = None;
    shared.soundless.store(false, Ordering::Relaxed);
    shared.video_out.store(!video, Ordering::Relaxed);
    shared.audio_out.store(shared.audio_stream.load(Ordering::Relaxed) == NO_STREAM, Ordering::Relaxed);
}

/// A seek that could not be made: the film plays on from where it is, the next picture to
/// come being where it is.
fn stay(shared: &Shared) {
    *shared.target.lock().unwrap() = (0.0, false);
    play_on(shared);
}

/// The sound is heard from here on, where its output had gone and is back.
fn play_on(shared: &Shared) {
    if let Some(sound) = shared.sound.as_ref() {
        sound.play_on();
    }
    shared.returns.store(false, Ordering::Relaxed);
}

/// Where a seek by time landed, judged by the picture packets that come after it.
///
/// A file with an index (Matroska, MP4) is taken to the key frame at or before the time asked
/// for, and the pictures from there to the time are decoded and not shown. A transport stream or
/// a DVD's program stream has no index: FFmpeg finds the place by the times of whatever packets
/// are there, and lands between two key frames. The decoder can begin only at the next one, so
/// the film went on from there -- up to a whole group of pictures later than asked (a film taken
/// up where it was left began again later; a step back went back less), with a decoder's
/// complaint for every picture passed over on the way.
///
/// So the first key frame after a seek is looked at. At or before the time: that is the place.
/// After it: the seek is made again from further back -- one second, then two, four, eight,
/// sixteen before the time -- until a key frame at or before the time comes first, or the
/// beginning has been tried. The pictures between two key frames, before the first key frame
/// read, are not given to the decoder, which could do nothing with them.
struct Landed {
    /// The time asked for, in the film's seconds.
    target: f64,
    /// How far before it the next try is.
    back: f64,
    /// Picture packets passed over with no key frame among them.
    passed: u32,
}

/// What [`Landed::judge`] makes of a picture packet.
#[derive(Debug, PartialEq)]
enum Judged {
    /// The film is where it was asked to be (or as near as it can be): play from this packet.
    Here,
    /// Between key frames: not for the decoder.
    Between,
    /// A key frame after the time asked for: seek again to this time, and judge again.
    Earlier(f64),
}

impl Landed {
    /// A key frame this much after the time asked for is still the one asked for: a time
    /// asked for is a float of seconds and a packet's a count of ticks.
    const NEAR: f64 = 0.06;
    /// How far back the last try is.
    const FURTHEST: f64 = 16.0;
    /// Picture packets with no key frame among them after which the file is taken not to mark
    /// its key frames, and is played as it comes.
    const UNMARKED: u32 = 600;

    /// `key`: the packet is a key frame; `time`: when it is shown, where the file says.
    fn judge(&mut self, key: bool, time: Option<f64>) -> Judged {
        if !key {
            self.passed += 1;
            return if self.passed > Self::UNMARKED { Judged::Here } else { Judged::Between };
        }
        match time {
            Some(time) if time > self.target + Self::NEAR && self.back <= Self::FURTHEST => {
                let to = (self.target - self.back).max(0.0);
                // The beginning tried, there is no further back.
                self.back = if to == 0.0 { f64::INFINITY } else { self.back * 2.0 };
                self.passed = 0;
                Judged::Earlier(to)
            }
            _ => Judged::Here,
        }
    }
}

/// Whether what is opened can only be read on: a stream with no way back (a server that sends a
/// film whole, a broadcast), and not a playlist, whose parts are had each by itself.
unsafe fn only_on(format: *const ffi::AVFormatContext) -> bool {
    let pb = (*format).pb;
    let playlist = !(*format).iformat.is_null() && matches!(CStr::from_ptr((*(*format).iformat).name).to_bytes(), b"hls" | b"dash");
    !pb.is_null() && (*pb).seekable == 0 && !playlist
}

/// Whether `seconds` of such a stream is still to come, read to `read_to` as it is: its key frame
/// further on than the reader is, by the file's index (MP4's), or, of a Matroska file, whose
/// index is what has been read, past all of that. FFmpeg, asked for any other place, reads the
/// rest of it away looking.
unsafe fn still_to_come(format: *mut ffi::AVFormatContext, stream: Option<usize>, start: f64, seconds: f64, read_to: f64) -> bool {
    let index = match stream {
        Some(index) => index as c_int,
        None => ffi::av_find_default_stream_index(format),
    };
    if index < 0 {
        return false;
    }
    let stream = *(*format).streams.add(index as usize);
    let base = (*stream).time_base;
    let stamp = ((seconds + start) * base.den as f64 / base.num.max(1) as f64) as i64;
    let entry = ffi::avformat_index_get_entry_from_timestamp(stream, stamp, ffi::AVSEEK_FLAG_BACKWARD as c_int);
    let matroska = !(*format).iformat.is_null() && CStr::from_ptr((*(*format).iformat).name).to_bytes().starts_with(b"matroska");
    seconds > read_to && !entry.is_null() && (matroska || (*entry).pos > ffi::avio_seek((*format).pb, 0, libc::SEEK_CUR))
}

/// The reader: the file's packets, sorted into the two queues, and seeks.
fn read(source: Arc<Source>, shared: Arc<Shared>) {
    let Source { format, video_stream, start, .. } = *source;
    unsafe {
        let mut packet = ffi::av_packet_alloc();
        // A file that keeps no times: found out at its first picture packet.
        let mut counted: Option<Counted> = None;
        let mut first_picture = true;
        // A seek in such a file that waits until enough has been read to judge where to go.
        let mut waiting: Option<f64> = None;
        // A seek by time just made, until it is seen where it landed: see `Landing`.
        let mut landing: Option<Landed> = None;
        // The film's time of the last packet read.
        let mut read_to = 0.0;
        let flags = if (*format).iformat.is_null() { 0 } else { (*(*format).iformat).flags };
        while !shared.stop.load(Ordering::Relaxed) {
            let (asked, number) = {
                let mut seek = shared.seek.lock().unwrap();
                (seek.take(), shared.asked.load(Ordering::Relaxed))
            };
            if let Some(seconds) = asked.or(waiting.take()) {
                match counted.as_mut() {
                    // Before the first picture packet it is not known whether the file keeps
                    // times (a film taken up where it was left is moved in at once): the seek
                    // waits for that packet. Asked of FFmpeg, a seek by time in a file with none
                    // reads the whole file looking for the time, finds none, and leaves the
                    // reader at its end.
                    None if first_picture && video_stream.is_some() && !shared.read_out.load(Ordering::Relaxed) => waiting = Some(seconds),
                    None if only_on(format) && !still_to_come(format, video_stream, start, seconds, read_to) => {
                        log::warn!("the stream can only be read on, and {seconds:.1} s is not further on in it: it plays on where it is");
                        stay(&shared);
                    }
                    None => {
                        let to = ((seconds + start) * ffi::AV_TIME_BASE as f64) as i64;
                        let pb = (*format).pb;
                        let before = if pb.is_null() { -1 } else { ffi::avio_seek(pb, 0, libc::SEEK_CUR) };
                        let sought = ffi::av_seek_frame(format, -1, to, ffi::AVSEEK_FLAG_BACKWARD as c_int);
                        if sought < 0 {
                            log::warn!("could not seek to {seconds:.1}: {}", error_text(sought));
                            let after = if pb.is_null() { -1 } else { ffi::avio_seek(pb, 0, libc::SEEK_CUR) };
                            if before >= 0 && after != before {
                                // A seek that reads on looking for its time (a file with no index)
                                // and fails leaves the reader wherever it gave up -- at the end,
                                // often, and the film then ended there. Back to where it was, by
                                // bytes, and everything from before thrown away, being from there.
                                let back = ffi::av_seek_frame(format, -1, before, ffi::AVSEEK_FLAG_BYTE as c_int);
                                if back < 0 {
                                    log::warn!("could not go back to byte {before} either: {}", error_text(back));
                                }
                                start_afresh(&shared, video_stream.is_some());
                            }
                            // Otherwise nothing has moved: what is in hand is still what comes
                            // next. Thrown away, as it was, the decoders lost their place for
                            // nothing.
                            stay(&shared);
                            landing = None;
                        } else {
                            start_afresh(&shared, video_stream.is_some());
                            landing = (video_stream.is_some() && !only_on(format)).then_some(Landed { target: seconds.max(0.0), back: 1.0, passed: 0 });
                        }
                    }
                    Some(film) => match film.index.seek(seconds) {
                        Some(landing) => {
                            let pos = match landing {
                                Landing::Key { pos, .. } | Landing::Bytes { pos } => pos,
                            };
                            let sought = ffi::av_seek_frame(format, -1, pos as i64, ffi::AVSEEK_FLAG_BYTE as c_int);
                            if sought < 0 {
                                log::warn!("could not go to byte {pos} for {seconds:.1} s: {}; the film cannot be moved in", error_text(sought));
                                shared.fixed.store(true, Ordering::Relaxed);
                                stay(&shared);
                            } else {
                                match landing {
                                    Landing::Key { time, .. } => {
                                        film.clock = time;
                                        film.looking = None;
                                        film.index.went_to(pos);
                                    }
                                    Landing::Bytes { .. } => {
                                        film.clock = seconds;
                                        film.looking = Some(0);
                                        film.index.jumped();
                                    }
                                }
                                film.beginning = false;
                                start_afresh(&shared, video_stream.is_some());
                            }
                        }
                        None if film.index.size() == 0 => {
                            log::warn!("a stream with no times and no end cannot be moved in");
                            shared.fixed.store(true, Ordering::Relaxed);
                            stay(&shared);
                        }
                        // Not enough read yet to judge where that is: read on, and ask again.
                        // What is decoded meanwhile is from before it, and is not shown.
                        None => waiting = Some(seconds),
                    },
                }
                // Made, or not to be made: what comes now is where the film is.
                if waiting.is_none() {
                    shared.moved.store(number, Ordering::Relaxed);
                    shared.news();
                }
            }
            // Waiting to judge a seek, more is wanted whatever is in hand.
            let held = waiting.is_none() && enough(&shared, video_stream.is_some());
            if shared.read_out.load(Ordering::Relaxed) || held {
                // Rest until that may have changed: whatever changes it rings `shared.reader`.
                shared.reader.wait_while(|| {
                    !shared.stop.load(Ordering::Relaxed)
                        && shared.seek.lock().unwrap().is_none()
                        && (shared.read_out.load(Ordering::Relaxed) || waiting.is_none() && enough(&shared, video_stream.is_some()))
                });
                continue;
            }
            let serial = shared.serial.load(Ordering::Relaxed);
            let got = ffi::av_read_frame(format, packet);
            if got == ffi::AVERROR(libc::EAGAIN as u32) {
                // The demuxer read and has no packet to give for it yet (MPEG-TS finding its
                // way back into step, RTSP's reordering, a few demuxers' packets of nothing):
                // asked again at once, as FFmpeg's own avformat_find_stream_info does. Nothing
                // here is opened non-blocking (AVFMT_FLAG_NONBLOCK, a device), so it never means
                // "nothing has come yet": FFmpeg's reading waits for that itself. It slept 8 ms
                // first, for nothing.
                continue;
            }
            if got == ffi::AVERROR_EOF && counted.is_none() {
                // The end, with no key frame since a seek: the time asked for is after the film's
                // last key frame, and the seek landed after that too. From further back, as for
                // a key frame that came too late; without this nothing more was shown at all.
                if let Some(Judged::Earlier(to)) = landing.as_mut().map(|landed| landed.judge(true, Some(f64::INFINITY))) {
                    let to = if to == 0.0 { -1.0 } else { to };
                    let sought = ffi::av_seek_frame(format, -1, ((to + start) * ffi::AV_TIME_BASE as f64) as i64, ffi::AVSEEK_FLAG_BACKWARD as c_int);
                    if sought >= 0 {
                        start_afresh(&shared, true);
                        continue;
                    }
                }
                landing = None;
            }
            if got < 0 {
                // The end, or the file could not be read further: either way the decoders are let
                // run dry. A failure is kept to be told apart from the end: taken for it, the film
                // closed with nothing said, and its server was told it had been watched to the end.
                // Some demuxers say "end of file" where reading failed; the reader's own error says.
                let error = if got != ffi::AVERROR_EOF {
                    got
                } else if !(*format).pb.is_null() && (*(*format).pb).error < 0 && (*(*format).pb).error != ffi::AVERROR_EOF {
                    (*(*format).pb).error
                } else {
                    0
                };
                if error != 0 && !shared.stop.load(Ordering::Relaxed) {
                    log::warn!("reading stopped: {}", error_text(error));
                    *shared.failed.lock().unwrap() = Some(error_text(error));
                }
                if let Some(film) = counted.as_mut() {
                    film.index.ended();
                    film.tell(&shared);
                }
                shared.video.push(None, serial);
                shared.audio.push(None, serial);
                shared.read_out.store(true, Ordering::Relaxed);
                shared.news();
                continue;
            }
            let stream = (*packet).stream_index as usize;
            let base = (**(*format).streams.add(stream)).time_base;
            let unit = base.num as f64 / base.den.max(1) as f64;
            if (*packet).dts != ffi::AV_NOPTS_VALUE {
                read_to = (*packet).dts as f64 * unit - start;
            }
            if let (Some(landed), true, true) = (landing.as_mut(), Some(stream) == video_stream, counted.is_none()) {
                let stamp = if (*packet).pts != ffi::AV_NOPTS_VALUE { (*packet).pts } else { (*packet).dts };
                let key = (*packet).flags & ffi::AV_PKT_FLAG_KEY as c_int != 0;
                let time = (stamp != ffi::AV_NOPTS_VALUE).then(|| stamp as f64 * unit - start);
                match landed.judge(key, time) {
                    Judged::Here => landing = None,
                    Judged::Between => {
                        ffi::av_packet_unref(packet);
                        continue;
                    }
                    Judged::Earlier(to) => {
                        // The beginning is asked for as a time before it: asked for by its own
                        // time, a stream whose pictures are stored out of order is entered just
                        // after its first key frame, whose place in the file is before its time.
                        let to = if to == 0.0 { -1.0 } else { to };
                        let sought = ffi::av_seek_frame(format, -1, ((to + start) * ffi::AV_TIME_BASE as f64) as i64, ffi::AVSEEK_FLAG_BACKWARD as c_int);
                        if sought < 0 {
                            // What was read is played from, as it was before this was looked at.
                            landing = None;
                        } else {
                            start_afresh(&shared, true);
                            ffi::av_packet_unref(packet);
                            continue;
                        }
                    }
                }
            }
            if Some(stream) == video_stream {
                let unstamped = (*packet).pts == ffi::AV_NOPTS_VALUE && (*packet).dts == ffi::AV_NOPTS_VALUE;
                if std::mem::take(&mut first_picture) && unstamped && (flags & ffi::AVFMT_NOTIMESTAMPS as c_int != 0 || (*format).nb_streams == 1) {
                    let parameters = (**(*format).streams.add(stream)).codecpar;
                    let stated = (*parameters).framerate;
                    let rate = timing::frame_rate(&[(stated.num, stated.den), shared.container_rate]);
                    let size = if (*format).pb.is_null() { 0 } else { ffi::avio_size((*format).pb).max(0) as u64 };
                    log::info!("the file keeps no times: its pictures are counted at {rate:.3} a second (the stream's own rate, or 25 where it states none)");
                    if size == 0 || flags & ffi::AVFMT_NO_BYTE_SEEK as c_int != 0 {
                        shared.fixed.store(true, Ordering::Relaxed);
                    }
                    shared.counted.store(true, Ordering::Relaxed);
                    counted = Some(Counted { index: timing::Index::new(size), clock: 0.0, looking: None, beginning: true, unit, step: 1.0 / rate, told: -1 });
                }
                if let Some(film) = counted.as_mut() {
                    let mut key = (*packet).flags & ffi::AV_PKT_FLAG_KEY as c_int != 0 || std::mem::take(&mut film.beginning);
                    let pos = if (*packet).pos >= 0 { (*packet).pos as u64 } else { ffi::avio_seek((*format).pb, 0, 1).max(0) as u64 };
                    if let Some(passed) = film.looking {
                        if !key && passed < LOOKED_FOR {
                            // Between key frames after a jump: nothing a decoder can start from.
                            film.looking = Some(passed + 1);
                            ffi::av_packet_unref(packet);
                            continue;
                        }
                        film.looking = None;
                        key = true;
                        // A key frame passed before keeps the time it had.
                        if let Some(known) = film.index.key_time(pos) {
                            film.clock = known;
                            film.index.went_to(pos);
                        }
                    }
                    // How long it lasts is the packet's own word where that is a length a picture
                    // can have. FFmpeg, having found no rate, gives the packets of such a stream
                    // one tick each after the first two seconds (HEVC with no timing in it: a
                    // 1 200 000th of a second), which is not one.
                    let said = (*packet).duration as f64 * film.unit;
                    let lasts = if said >= 0.001 { said } else { film.step };
                    film.index.passed(pos, (*packet).size.max(0) as u64, film.clock, lasts, key);
                    // Numbered in the order read: told apart by every decoder, and how much is
                    // in hand known. Not when its picture is shown: see `timing`.
                    let stamp = (film.clock / film.unit).round() as i64;
                    (*packet).pts = stamp;
                    (*packet).dts = stamp;
                    film.clock += lasts;
                    if film.clock as i64 != film.told {
                        film.told = film.clock as i64;
                        film.tell(&shared);
                    }
                }
            }
            let queue = if Some(stream) == video_stream {
                Some(&shared.video)
            } else if stream as u64 == shared.audio_stream.load(Ordering::Relaxed) && shared.heard() {
                Some(&shared.audio)
            } else if stream as u64 == shared.subtitle_stream.load(Ordering::Relaxed) {
                Some(&shared.subtitle)
            } else {
                None
            };
            match queue {
                Some(queue) => {
                    let stamp = if (*packet).pts != ffi::AV_NOPTS_VALUE { (*packet).pts } else { (*packet).dts };
                    let time = if stamp == ffi::AV_NOPTS_VALUE { f64::NAN } else { stamp as f64 * unit };
                    queue.push_at(Some(Packet(packet)), serial, time);
                    packet = ffi::av_packet_alloc();
                }
                None => ffi::av_packet_unref(packet),
            }
        }
        ffi::av_packet_free(&mut packet);
    }
}

unsafe fn colour_of(frame: *const ffi::AVFrame) -> Colour {
    let space = (*frame).colorspace;
    let format = (*frame).format;
    Colour {
        // A file that does not say is taken by its size, as every player takes it.
        hd: space == ffi::AVCOL_SPC_BT709 || (space == ffi::AVCOL_SPC_UNSPECIFIED && (*frame).height >= 720),
        wide: space == ffi::AVCOL_SPC_BT2020_NCL || space == ffi::AVCOL_SPC_BT2020_CL,
        // A JPEG's own layouts are the whole range whatever the frame says.
        full_range: (*frame).color_range == ffi::AVCOL_RANGE_JPEG || jpeg_layout(format),
        light: match (*frame).color_trc {
            trc if trc == ffi::AVCOL_TRC_SMPTE2084 => Light::Pq,
            trc if trc == ffi::AVCOL_TRC_ARIB_STD_B67 => Light::Hlg,
            _ => Light::Ordinary,
        },
    }
}

/// Whether a layout is one of JPEG's, whose numbers take the whole range (`yuvj444p` and the
/// like, and grey): what swscale takes them to be, whatever the frame says.
fn jpeg_layout(format: c_int) -> bool {
    [
        ffi::AV_PIX_FMT_YUVJ420P,
        ffi::AV_PIX_FMT_YUVJ411P,
        ffi::AV_PIX_FMT_YUVJ422P,
        ffi::AV_PIX_FMT_YUVJ444P,
        ffi::AV_PIX_FMT_YUVJ440P,
        ffi::AV_PIX_FMT_GRAY8,
        ffi::AV_PIX_FMT_YA8,
    ]
    .contains(&format)
}

/// Make a decoder's frame into something [`crate::screen`] can draw: as it is where it can
/// be, and otherwise brought to main memory and to three eight-bit planes. With it, how its
/// numbers become colours (`colour`, the frame's own as it was decoded): as they were, but for a
/// picture whose numbers were made here from red, green and blue.
unsafe fn settle(frame: *mut ffi::AVFrame, colour: Colour, scaler: &mut *mut ffi::SwsContext) -> Option<(*mut ffi::AVFrame, Pixels, Colour)> {
    let format = (*frame).format;
    let _ = format;
    #[cfg(target_os = "macos")]
    if format == ffi::AV_PIX_FMT_VIDEOTOOLBOX {
        // Eight- and ten-bit pictures stay where they are, as VA-API's do on Linux. Ten-bit ones
        // (P010) came down to main memory and were converted there every frame until 11-18.
        let frames = (*frame).hw_frames_ctx;
        let software = if frames.is_null() { ffi::AV_PIX_FMT_NONE } else { (*((*frames).data as *const ffi::AVHWFramesContext)).sw_format };
        let kind = match software {
            f if f == ffi::AV_PIX_FMT_NV12 => Some(Pixels::VideoToolbox),
            f if f == ffi::AV_PIX_FMT_P010LE => Some(Pixels::VideoToolbox10),
            _ => None,
        };
        if let (Some(kind), true) = (kind, std::env::var("SPATIAND_MEDIA_COPY").is_err()) {
            let kept = ffi::av_frame_alloc();
            ffi::av_frame_move_ref(kept, frame);
            return Some((kept, kind, colour));
        }
    }
    #[cfg(target_os = "linux")]
    if format == ffi::AV_PIX_FMT_VAAPI {
        // An eight- or ten-bit picture is lent as it is: mapped, not copied, and the mapping
        // keeps the surface until the picture is dropped. Anything else comes down to main
        // memory. Ten bits came down too until 2026-11-17, and were converted there: a 4K HDR
        // film decoded by the Deck's GPU then played slower than in software (26 a second).
        let frames = (*frame).hw_frames_ctx;
        let software = if frames.is_null() { ffi::AV_PIX_FMT_NONE } else { (*((*frames).data as *const ffi::AVHWFramesContext)).sw_format };
        let kind = match software {
            f if f == ffi::AV_PIX_FMT_NV12 => Some(Pixels::Dmabuf),
            f if f == ffi::AV_PIX_FMT_P010LE => Some(Pixels::Dmabuf10),
            _ => None,
        };
        if let (Some(kind), true) = (kind, std::env::var("SPATIAND_MEDIA_COPY").is_err()) {
            let mut lent = ffi::av_frame_alloc();
            (*lent).format = ffi::AV_PIX_FMT_DRM_PRIME;
            if ffi::av_hwframe_map(lent, frame, (ffi::AV_HWFRAME_MAP_READ | ffi::AV_HWFRAME_MAP_DIRECT) as c_int) >= 0 {
                ffi::av_frame_copy_props(lent, frame);
                ffi::av_frame_unref(frame);
                return Some((lent, kind, colour));
            }
            ffi::av_frame_free(&mut lent);
        }
    }
    let mut held = ffi::av_frame_alloc();
    if !(*frame).hw_frames_ctx.is_null() {
        if ffi::av_hwframe_transfer_data(held, frame, 0) < 0 {
            ffi::av_frame_free(&mut held);
            return None;
        }
        ffi::av_frame_copy_props(held, frame);
        ffi::av_frame_unref(frame);
    } else {
        ffi::av_frame_move_ref(held, frame);
    }
    let format = (*held).format;
    let _ = format;
    let pixels = match (*held).format {
        f if f == ffi::AV_PIX_FMT_YUV420P || f == ffi::AV_PIX_FMT_YUVJ420P => Some(Pixels::Planar420),
        f if f == ffi::AV_PIX_FMT_YUV420P10LE => Some(Pixels::Planar420Ten),
        f if f == ffi::AV_PIX_FMT_NV12 => Some(Pixels::Nv12),
        _ => None,
    };
    if let Some(pixels) = pixels {
        return Some((held, pixels, colour));
    }
    // Anything else -- 4:2:2, a palette, ten bits packed another way -- is converted: to ten
    // bits if it had more than eight, so that an HDR film keeps the steps its curve needs.
    let deep = {
        let described = ffi::av_pix_fmt_desc_get((*held).format);
        !described.is_null() && (*described).comp[0].depth > 8
    };
    let (to, kind) = if deep { (ffi::AV_PIX_FMT_YUV420P10LE, Pixels::Planar420Ten) } else { (ffi::AV_PIX_FMT_YUV420P, Pixels::Planar420) };
    let (width, height) = ((*held).width, (*held).height);
    *scaler = ffi::sws_getCachedContext(
        *scaler, width, height, (*held).format, width, height, to, ffi::SWS_BILINEAR as c_int,
        ptr::null_mut(), ptr::null_mut(), ptr::null(),
    );
    if scaler.is_null() {
        ffi::av_frame_free(&mut held);
        return None;
    }
    // Colours are left as they are: only the layout changes, so the same matrix and the same
    // range still apply afterwards. swscale, told nothing, takes a JPEG's layouts (4:2:2 and
    // 4:4:4 pictures, grey ones) to be the whole range and makes them broadcast's 16 to 235,
    // and makes red, green and blue (a PNG) broadcast's too -- and the screen was told the whole
    // range, from the frame: the picture washed out, its black grey and its white dim. So the
    // range is kept, and red, green and blue are made the whole range, by BT.601's matrix.
    let described = ffi::av_pix_fmt_desc_get((*held).format);
    let rgb = !described.is_null() && (*described).flags & (ffi::AV_PIX_FMT_FLAG_RGB | ffi::AV_PIX_FMT_FLAG_PAL) as u64 != 0;
    let (mut inverse, mut source_range, mut table, mut range) = (ptr::null_mut(), 0, ptr::null_mut(), 0);
    let (mut brightness, mut contrast, mut saturation) = (0, 0, 0);
    if ffi::sws_getColorspaceDetails(*scaler, &mut inverse, &mut source_range, &mut table, &mut range, &mut brightness, &mut contrast, &mut saturation) >= 0 {
        let wanted = if rgb { 1 } else { source_range };
        let matrix = if rgb { ffi::sws_getCoefficients(ffi::SWS_CS_ITU601 as c_int) } else { table as *const c_int };
        if range != wanted || (rgb && table as *const c_int != matrix) {
            ffi::sws_setColorspaceDetails(*scaler, inverse, source_range, matrix, wanted, brightness, contrast, saturation);
        }
    }
    let colour = if rgb { Colour { hd: false, wide: false, full_range: true, light: colour.light } } else { colour };
    let mut plain = ffi::av_frame_alloc();
    (*plain).format = to;
    (*plain).width = width;
    (*plain).height = height;
    if ffi::av_frame_get_buffer(plain, 0) < 0 {
        ffi::av_frame_free(&mut plain);
        ffi::av_frame_free(&mut held);
        return None;
    }
    ffi::sws_scale(*scaler, (*held).data.as_ptr() as *const *const u8, (*held).linesize.as_ptr(), 0, height, (*plain).data.as_mut_ptr(), (*plain).linesize.as_mut_ptr());
    ffi::av_frame_copy_props(plain, held);
    ffi::av_frame_free(&mut held);
    Some((plain, kind, colour))
}

/// A MediaCodec picture drawn into its decoder's reader, and taken from it: the codec's buffer
/// rendered (which gives it back to the codec), then the reader's picture of the same time waited
/// for. Only then is the next drawn (see `crate::mediacodec`). None if it never arrives.
#[cfg(target_os = "android")]
unsafe fn drawn(frame: *mut ffi::AVFrame, decoder: &Decoder, complained: &mut bool) -> Option<crate::mediacodec::Image> {
    let reader = decoder.reader.as_ref()?;
    // The time the codec was given for this picture, in microseconds, as FFmpeg gave it.
    let base = (*decoder.context).pkt_timebase;
    let pts = (*frame).pts;
    let expected = (pts != ffi::AV_NOPTS_VALUE).then(|| {
        if base.num > 0 && base.den > 0 {
            ffi::av_rescale_q(pts, base, ffi::AVRational { num: 1, den: 1_000_000 })
        } else {
            pts
        }
    });
    if ffi::av_mediacodec_release_buffer((*frame).data[3].cast(), 1) < 0 {
        return None;
    }
    let image = reader.take(expected, Duration::from_millis(100));
    if image.is_none() && !std::mem::replace(complained, true) {
        log::warn!("a picture MediaCodec drew never reached its reader; it is skipped");
    }
    image
}

fn decode_pictures(decoder: Decoder, stream: Stream, _on_gpu: bool, start: f64, shared: Arc<Shared>, generation: u64) {
    unsafe {
        let cover = (*stream.of).disposition & ffi::AV_DISPOSITION_ATTACHED_PIC as c_int != 0;
        // A film the container says is interlaced: its pictures are, whatever the decoder says
        // of each (MediaCodec's say nothing). `SPATIAND_MEDIA_DEINTERLACE=0` shows them woven,
        // `=blend` has their fields blended as they are drawn, as where there is no deinterlacer.
        let order = (*(*stream.of).codecpar).field_order;
        let woven = order != ffi::AV_FIELD_UNKNOWN && order != ffi::AV_FIELD_PROGRESSIVE;
        let asked = std::env::var("SPATIAND_MEDIA_DEINTERLACE");
        let deinterlacing = asked.as_deref() != Ok("0");
        let blend_asked = asked.as_deref() == Ok("blend");
        let mut deinterlacer: Option<crate::deinterlace::Deinterlacer> = None;
        // Pictures of this shape have no deinterlacer to go through: their fields are blended
        // as they are drawn.
        let mut blend_only = blend_asked;
        // What the deinterlacer has made, waiting to be taken as a decoder's picture would be.
        let mut made: VecDeque<*mut ffi::AVFrame> = VecDeque::new();
        let mut frame = ffi::av_frame_alloc();
        let mut scaler: *mut ffi::SwsContext = ptr::null_mut();
        let mut serial = shared.serial.load(Ordering::Relaxed);
        let mut complained = false;
        // The pictures' times, where the file keeps none or a picture comes without its own.
        let mut count = timing::Count::default();
        #[cfg(target_os = "android")]
        let mut lost = false;
        let mine = || shared.video_generation.load(Ordering::Relaxed) == generation;
        while !shared.stop.load(Ordering::Relaxed) && mine() {
            let Ok((packet, packet_serial)) = shared.video.pop(&shared.reader) else { continue };
            *shared.video_alive.lock().unwrap() = Instant::now();
            if packet_serial != shared.serial.load(Ordering::Relaxed) {
                continue;
            }
            if packet_serial != serial {
                ffi::avcodec_flush_buffers(decoder.context);
                serial = packet_serial;
                count.restart();
                // What the deinterlacer holds is from before the move.
                deinterlacer = None;
                for mut old in made.drain(..) {
                    ffi::av_frame_free(&mut old);
                }
            }
            let ending = packet.is_none();
            if let Some(packet) = packet.as_ref() {
                // Where the reader is: the first packet since it moved is where counting starts.
                let stamp = if (*packet.0).dts != ffi::AV_NOPTS_VALUE { (*packet.0).dts } else { (*packet.0).pts };
                if stamp != ffi::AV_NOPTS_VALUE {
                    count.begin(stamp as f64 * decoder.time_base - start);
                }
            }
            let sent = ffi::avcodec_send_packet(decoder.context, packet.as_ref().map_or(ptr::null(), |p| p.0));
            if sent < 0 && !ending && !std::mem::replace(&mut complained, true) {
                log::warn!("a picture would not decode: {}", error_text(sent));
            }
            let mut flushed = false;
            loop {
                // The next picture: what the deinterlacer has made, or the decoder's next -- put
                // through the deinterlacer first if it is two fields woven -- or, at the end, what
                // the deinterlacer was still holding.
                let mut fields = false;
                if let Some(mut done) = made.pop_front() {
                    ffi::av_frame_move_ref(frame, done);
                    ffi::av_frame_free(&mut done);
                } else if ffi::avcodec_receive_frame(decoder.context, frame) >= 0 {
                    let interlaced = deinterlacing && ((*frame).flags & ffi::AV_FRAME_FLAG_INTERLACED as c_int != 0 || woven);
                    if interlaced {
                        if deinterlacer.as_ref().is_some_and(|d| !d.fits(frame)) {
                            deinterlacer = None;
                            blend_only = blend_asked;
                        }
                        if deinterlacer.is_none() && !blend_only {
                            match crate::deinterlace::Deinterlacer::new(frame, (*decoder.context).pkt_timebase) {
                                Ok(Some(made)) => deinterlacer = Some(made),
                                Ok(None) => {
                                    log::info!("the film is interlaced: its fields are blended as they are drawn (no deinterlacer for pictures where these are)");
                                    blend_only = true;
                                }
                                Err(e) => {
                                    log::warn!("{e}; the film's fields are blended as they are drawn");
                                    blend_only = true;
                                }
                            }
                        }
                        if let Some(d) = deinterlacer.as_mut() {
                            match d.run(frame) {
                                Ok(out) => {
                                    made.extend(out);
                                    ffi::av_frame_unref(frame);
                                    continue;
                                }
                                Err(e) => {
                                    log::warn!("{e}; the film's fields are blended as they are drawn");
                                    deinterlacer = None;
                                    blend_only = true;
                                }
                            }
                        }
                        fields = true;
                    }
                } else if ending && !std::mem::replace(&mut flushed, true) {
                    if let Some(d) = deinterlacer.as_mut() {
                        made.extend(d.run(ptr::null_mut()).unwrap_or_default());
                        deinterlacer = None;
                    }
                    continue;
                } else {
                    break;
                }
                // Stopped, nothing more is made: the room for pictures is not waited for then,
                // and every picture the decoder still held went on into the queue -- on Android
                // into the reader, until every one of its pictures was held.
                if shared.stop.load(Ordering::Relaxed) || !mine() {
                    ffi::av_frame_unref(frame);
                    break;
                }
                // Its own time, where the file keeps times. Where it keeps none the packets were
                // only numbered in the order they were read, and the pictures are counted, at
                // the rate the stream states (`timing`). A picture with no time in a film that
                // has them is a frame after the one before: it was "at nought", and shown at once.
                let stamp = (*frame).best_effort_timestamp;
                let own = (stamp != ffi::AV_NOPTS_VALUE && !shared.counted.load(Ordering::Relaxed)).then(|| stamp as f64 * decoder.time_base - start);
                let stated = (*decoder.context).framerate;
                let rate = timing::frame_rate(&[(stated.num, stated.den), shared.container_rate]);
                let time = count.time(own, rate, (*frame).repeat_pict);
                // Pictures from before where a seek was aimed are decoded only to get to the
                // ones after: a seek lands on the key frame before its target.
                // A song's cover is its one picture, at nought, wherever the song is taken up:
                // thrown away as from before the target, a song taken up past 5 s had none.
                let target = shared.target.lock().unwrap().0;
                if time < target - 0.001 && serial == shared.serial.load(Ordering::Relaxed) && !cover {
                    ffi::av_frame_unref(frame);
                    continue;
                }
                let colour = colour_of(frame);
                let (width, height) = ((*frame).width.max(0) as u32, (*frame).height.max(0) as u32);
                // Android's decoder's picture: in its reader, on the GPU, nothing of it in the frame.
                #[cfg(target_os = "android")]
                let image = if (*frame).format == ffi::AV_PIX_FMT_MEDIACODEC {
                    let image = drawn(frame, &decoder, &mut lost);
                    ffi::av_frame_unref(frame);
                    if image.is_none() {
                        continue;
                    }
                    image
                } else {
                    None
                };
                #[cfg(target_os = "android")]
                let settled = if image.is_some() { Some((ptr::null_mut(), Pixels::HardwareBuffer, colour)) } else { settle(frame, colour, &mut scaler) };
                #[cfg(not(target_os = "android"))]
                let settled = settle(frame, colour, &mut scaler);
                let Some((held, pixels, colour)) = settled else {
                    ffi::av_frame_unref(frame);
                    continue;
                };
                let picture = Picture {
                    frame: held,
                    pixels,
                    width,
                    height,
                    time,
                    colour,
                    fields,
                    serial,
                    #[cfg(target_os = "android")]
                    image,
                };
                // Waiting for room is not being stuck: `Player::watch_decoder` sees it waits.
                // Whatever ends the wait is notified on `room` (see `Shared::room`).
                let mut pictures = shared.pictures.lock().unwrap();
                while pictures.len() >= PICTURES_AHEAD && !shared.stop.load(Ordering::Relaxed) && serial == shared.serial.load(Ordering::Relaxed) && mine() {
                    pictures = shared.room.wait(pictures).unwrap();
                }
                let pushed = serial == shared.serial.load(Ordering::Relaxed) && mine();
                if pushed {
                    pictures.push_back(picture);
                }
                drop(pictures);
                *shared.video_alive.lock().unwrap() = Instant::now();
                if pushed {
                    shared.news();
                }
            }
            if ending {
                ffi::avcodec_flush_buffers(decoder.context);
                if serial == shared.serial.load(Ordering::Relaxed) {
                    shared.video_out.store(true, Ordering::Relaxed);
                    shared.news();
                }
            }
        }
        for mut old in made.drain(..) {
            ffi::av_frame_free(&mut old);
        }
        ffi::av_frame_free(&mut frame);
        ffi::sws_freeContext(scaler);
    }
}

/// The sound's track cannot be decoded. A film with pictures plays on without it, keeping time
/// by the wall; a file of sound alone has nothing else to play, and is over, failed, with why:
/// counted done, its one track let the reader rest with enough in hand, the file was never read
/// to its end, and the song sat "playing" with nothing, for ever.
fn cannot_be_heard(shared: &Shared, why: &str) {
    if shared.pictured || shared.soundless.swap(true, Ordering::Relaxed) {
        return;
    }
    *shared.failed.lock().unwrap() = Some(format!("its sound cannot be decoded: {why}"));
    shared.news();
}

/// How many packets in a row a sound decoder that has never made anything may fail on before
/// its track is taken to be one it cannot decode: a decoder joined part way into a stream fails
/// on a few before it finds its feet, one given what it cannot read fails on all of them.
const FAILED_PACKETS: u32 = 48;

fn decode_sound(streams: Vec<Stream>, start: f64, shared: Arc<Shared>) {
    let Some(sound) = shared.sound.clone() else { return };
    unsafe {
        let mut frame = ffi::av_frame_alloc();
        // Which track it is of, and whether the voice it was made for has a place for what is overhead.
        let mut decoder: Option<((u64, bool), Decoder)> = None;
        // The track whose sound cannot be made, if one has been found so, and why.
        let mut broken: Option<(u64, String)> = None;
        let mut resampler: *mut ffi::SwrContext = ptr::null_mut();
        // What the resampler was made for: a track may change its mind part way through.
        let mut made_for = (0, 0, 0);
        let mut serial = shared.serial.load(Ordering::Relaxed);
        let (mut rate, mut channels) = (0, 0);
        let mut stretch = crate::stretch::Stretch::new(48_000, 2);
        // The film's time of the next sound the stretcher gives, while it is in use.
        let mut stretched_to: Option<f64> = None;
        let mut to: ffi::AVChannelLayout = std::mem::zeroed();
        // Whether the decoder has made any sound since it was opened, and if not, how many
        // packets in a row it has failed on and the last failure: a decoder that opens and then
        // fails on every packet (sound in the file not what its track says it is) made nothing,
        // the reader read the whole file in no time, and the song "ended" with nothing said.
        let (mut made_any, mut failures, mut last_failure) = (false, 0u32, 0 as c_int);
        while !shared.stop.load(Ordering::Relaxed) {
            let Ok((packet, packet_serial)) = shared.audio.pop(&shared.reader) else { continue };
            if packet_serial != shared.serial.load(Ordering::Relaxed) {
                continue;
            }
            // What the voice takes, which a track of other channels chosen changes
            // (`Sound::reshape`): the resampler and the stretcher made for it again. Asked once the
            // packet is here, for it may have been waited for while another track was chosen (at a
            // film's end, or while the network was slow): the new track's decoder was then opened
            // for the old voice, and one with objects was heard without them to its end.
            if (sound.rate() as c_int, sound.channels() as c_int) != (rate, channels) {
                (rate, channels) = (sound.rate() as c_int, sound.channels() as c_int);
                stretch = crate::stretch::Stretch::new(rate as u32, channels as u16);
                stretched_to = None;
                ffi::swr_free(&mut resampler);
                ffi::av_channel_layout_uninit(&mut to);
                // The height layouts by name: for ten and twelve channels FFmpeg's own guess is
                // not the order the room's sink names them in.
                let named = match channels {
                    10 => Some(c"5.1.4"),
                    12 => Some(c"7.1.4"),
                    _ => None,
                };
                if named.map_or(true, |name| ffi::av_channel_layout_from_string(&mut to, name.as_ptr()) < 0) {
                    ffi::av_channel_layout_default(&mut to, channels);
                }
            }
            // The decoder is for whichever stream is chosen, made when its first packet comes.
            let wanted = shared.audio_stream.load(Ordering::Relaxed);
            let overhead = channels == crate::objects::CHANNELS as c_int;
            let is_broken = |broken: &Option<(u64, String)>| broken.as_ref().is_some_and(|(stream, _)| *stream == wanted);
            if !is_broken(&broken) && decoder.as_ref().map(|(made_as, _)| *made_as) != Some((wanted, overhead)) {
                let mut why = String::from("it has no such track");
                decoder = streams.get(wanted as usize).and_then(|stream| match open_sound(stream.of, channels) {
                    Ok((decoder, _)) => Some(((wanted, overhead), decoder)),
                    Err(e) => {
                        log::warn!("no sound from this track: {e}; the film keeps time without it");
                        why = e;
                        None
                    }
                });
                if decoder.is_none() {
                    broken = Some((wanted, why));
                }
                (made_any, failures) = (false, 0);
            }
            // A track that cannot be heard is asked again of nobody, and is done with at once:
            // waited for, its end never came and the film stood still at its first picture.
            let decoder = match decoder.as_ref() {
                Some((_, decoder)) if !is_broken(&broken) => decoder,
                _ => {
                    if packet_serial == shared.serial.load(Ordering::Relaxed) {
                        shared.audio_out.store(true, Ordering::Relaxed);
                        shared.news();
                        cannot_be_heard(&shared, broken.as_ref().map_or("", |(_, why)| why.as_str()));
                    }
                    continue;
                }
            };
            if packet_serial != serial {
                ffi::avcodec_flush_buffers(decoder.context);
                serial = packet_serial;
                stretch.reset();
                stretched_to = None;
            }
            let ending = packet.is_none();
            if let Some(packet) = packet.as_ref() {
                if (*packet.0).stream_index as u64 != wanted {
                    continue;
                }
            }
            let given = packet.as_ref().map_or(ptr::null(), |p| p.0 as *const ffi::AVPacket);
            let sent = ffi::avcodec_send_packet(decoder.context, given);
            let mut failed = sent < 0 && sent != ffi::AVERROR(libc::EAGAIN as u32) && sent != ffi::AVERROR_EOF;
            if failed {
                last_failure = sent;
            }
            let mut made_now = false;
            loop {
                let received = ffi::avcodec_receive_frame(decoder.context, frame);
                if received < 0 {
                    if received != ffi::AVERROR(libc::EAGAIN as u32) && received != ffi::AVERROR_EOF {
                        failed = true;
                        last_failure = received;
                    }
                    break;
                }
                made_now = true;
                let stamp = (*frame).best_effort_timestamp;
                let time = if stamp == ffi::AV_NOPTS_VALUE { f64::NAN } else { stamp as f64 * decoder.time_base - start };
                let shape = ((*frame).format, (*frame).sample_rate, (*frame).ch_layout.nb_channels);
                if resampler.is_null() || shape != made_for {
                    ffi::swr_free(&mut resampler);
                    let made = ffi::swr_alloc_set_opts2(
                        &mut resampler, &to, ffi::AV_SAMPLE_FMT_FLT, rate, &(*frame).ch_layout, (*frame).format, (*frame).sample_rate, 0, ptr::null_mut(),
                    );
                    if made < 0 || ffi::swr_init(resampler) < 0 {
                        // Sound of a shape nothing can be made of (no rate, no channels): as a
                        // track with no decoder.
                        log::warn!("no sound from this track: it cannot be resampled ({} Hz, {} channels); the film keeps time without it", shape.1, shape.2);
                        ffi::swr_free(&mut resampler);
                        ffi::av_frame_unref(frame);
                        let why = format!("its sound is of a shape nothing can be made of ({} Hz, {} channels)", shape.1, shape.2);
                        if serial == shared.serial.load(Ordering::Relaxed) {
                            shared.audio_out.store(true, Ordering::Relaxed);
                            shared.news();
                            cannot_be_heard(&shared, &why);
                        }
                        broken = Some((wanted, why));
                        break;
                    }
                    made_for = shape;
                }
                let room = ffi::swr_get_out_samples(resampler, (*frame).nb_samples).max(0) as usize;
                let mut samples = vec![0f32; room * channels as usize];
                let mut out = samples.as_mut_ptr() as *mut u8;
                let made = ffi::swr_convert(resampler, &mut out, room as c_int, (*frame).extended_data as *mut *const u8, (*frame).nb_samples);
                ffi::av_frame_unref(frame);
                if made <= 0 {
                    continue;
                }
                samples.truncate(made as usize * channels as usize);
                // Sound from before where a seek was aimed is not heard, as its pictures are
                // not seen.
                let target = shared.target.lock().unwrap().0;
                let length = made as f64 / rate as f64;
                if time.is_finite() && time + length < target {
                    continue;
                }
                // At any pace but the film's own the sound goes through the stretcher, which
                // gives back a different amount of it and knows what moment of the film each
                // of its samples is.
                let speed = f32::from_bits(shared.speed.load(Ordering::Relaxed)) as f64;
                let (samples, time) = if (speed - 1.0).abs() < 0.001 {
                    if stretched_to.take().is_some() {
                        stretch.reset();
                    }
                    (samples, time)
                } else {
                    let at = *stretched_to.get_or_insert(if time.is_finite() { time } else { 0.0 });
                    let out = stretch.feed(&samples, speed);
                    stretched_to = Some(at + (out.len() / channels as usize) as f64 / rate as f64 * speed);
                    if out.is_empty() {
                        continue;
                    }
                    (out, at)
                };
                let block = Block { samples, channels: channels as u16, time, serial };
                // Waits on the sound's bell, which the output rings as it makes room, and which
                // a seek (`Sound::clear`) and the film closing (`Sound::stop`) ring after
                // changing what is looked at here.
                sound.offer_waiting(&block, || shared.stop.load(Ordering::Relaxed) || serial != shared.serial.load(Ordering::Relaxed));
            }
            if made_now {
                (made_any, failures) = (true, 0);
            } else if failed && !made_any {
                failures += 1;
            }
            // Nothing made of it, and it fails on packet after packet (or on every one there
            // was): as a track with no decoder.
            if !made_any && (failures >= FAILED_PACKETS || ending && failures > 0) && !is_broken(&broken) {
                let why = format!("FFmpeg's {} decoder failed on every packet of it ({})", text((*(*decoder.context).codec).name).unwrap_or_default(), error_text(last_failure));
                log::warn!("no sound from this track: {why}; the film keeps time without it");
                if serial == shared.serial.load(Ordering::Relaxed) {
                    shared.audio_out.store(true, Ordering::Relaxed);
                    shared.news();
                    cannot_be_heard(&shared, &why);
                }
                broken = Some((wanted, why));
                continue;
            }
            if ending {
                ffi::avcodec_flush_buffers(decoder.context);
                if serial == shared.serial.load(Ordering::Relaxed) {
                    shared.audio_out.store(true, Ordering::Relaxed);
                    shared.news();
                }
            }
        }
        ffi::av_frame_free(&mut frame);
        ffi::swr_free(&mut resampler);
        ffi::av_channel_layout_uninit(&mut to);
    }
}

/// The words: a subtitle track's packets made into cues as they come. There are few of them
/// and each is small, so nothing here waits for room.
/// `frame` is the film's picture's size: what a disc's subtitle pictures are placed in where
/// their decoder does not say the size of the screen they were made for.
fn decode_words(streams: Vec<Stream>, start: f64, frame: (u32, u32), shared: Arc<Shared>) {
    unsafe {
        let mut decoder: Option<(u64, Decoder)> = None;
        while !shared.stop.load(Ordering::Relaxed) {
            let Ok((packet, serial)) = shared.subtitle.pop(&shared.reader) else { continue };
            let Some(packet) = packet else { continue };
            if serial != shared.serial.load(Ordering::Relaxed) {
                continue;
            }
            let wanted = shared.subtitle_stream.load(Ordering::Relaxed);
            if (*packet.0).stream_index as u64 != wanted {
                continue;
            }
            if decoder.as_ref().map(|(stream, _)| *stream) != Some(wanted) {
                decoder = streams.get(wanted as usize).and_then(|stream| open_decoder(stream.of, false).ok()).map(|(decoder, _)| (wanted, decoder));
            }
            let Some((_, decoder)) = decoder.as_ref() else { continue };
            let mut said: ffi::AVSubtitle = std::mem::zeroed();
            let mut got: c_int = 0;
            if ffi::avcodec_decode_subtitle2(decoder.context, &mut said, &mut got, packet.0) < 0 || got == 0 {
                continue;
            }
            let stamp = (*packet.0).pts;
            let begins = if said.pts != ffi::AV_NOPTS_VALUE {
                said.pts as f64 / ffi::AV_TIME_BASE as f64 - start
            } else if stamp != ffi::AV_NOPTS_VALUE {
                stamp as f64 * decoder.time_base - start
            } else {
                ffi::avsubtitle_free(&mut said);
                continue;
            } + said.start_display_time as f64 / 1000.0;
            // How long: what the subtitle says, or its packet, or a few seconds -- a disc's
            // picture says nothing and is ended by the next one.
            let shown = said.end_display_time.saturating_sub(said.start_display_time) as f64 / 1000.0;
            let lasts = if shown > 0.0 && said.end_display_time != u32::MAX {
                shown
            } else if (*packet.0).duration > 0 {
                (*packet.0).duration as f64 * decoder.time_base
            } else {
                6.0
            };
            // The screen the pictures were placed on: the decoder's, or else the film's (a DVD's
            // and a DVB broadcast's often say none, and placed by 1 x 1 they were off the screen),
            // or else a DVD's.
            let (frame_w, frame_h) = match ((*decoder.context).width, (*decoder.context).height) {
                (w, h) if w > 0 && h > 0 => (w as f32, h as f32),
                _ if frame.0 > 0 && frame.1 > 0 => (frame.0 as f32, frame.1 as f32),
                _ => (720.0, 576.0),
            };
            let rects = if said.rects.is_null() { &[][..] } else { std::slice::from_raw_parts(said.rects, said.num_rects as usize) };
            let mut lines: Vec<String> = Vec::new();
            let mut pictures: Vec<Words> = Vec::new();
            for rect in rects {
                let rect = &**rect;
                if !rect.ass.is_null() {
                    lines.push(subs::plain(&CStr::from_ptr(rect.ass).to_string_lossy()));
                } else if !rect.text.is_null() {
                    lines.push(CStr::from_ptr(rect.text).to_string_lossy().trim().to_string());
                } else if !rect.data[0].is_null() && !rect.data[1].is_null() && rect.w > 0 && rect.h > 0 {
                    // Each byte of the picture is a place in a list of 256 colours.
                    let (w, h, stride) = (rect.w as usize, rect.h as usize, rect.linesize[0] as usize);
                    let colours = std::slice::from_raw_parts(rect.data[1] as *const u32, 256);
                    let mut rgba = Vec::with_capacity(w * h * 4);
                    for row in 0..h {
                        for index in std::slice::from_raw_parts(rect.data[0].add(row * stride), w) {
                            let argb = colours[*index as usize];
                            rgba.extend_from_slice(&[(argb >> 16) as u8, (argb >> 8) as u8, argb as u8, (argb >> 24) as u8]);
                        }
                    }
                    pictures.push(Words::Picture {
                        rgba,
                        width: rect.w as u32,
                        height: rect.h as u32,
                        place: [rect.x as f32 / frame_w, rect.y as f32 / frame_h, rect.w as f32 / frame_w, rect.h as f32 / frame_h],
                    });
                }
            }
            ffi::avsubtitle_free(&mut said);
            let mut cues = shared.cues.lock().unwrap();
            if serial != shared.serial.load(Ordering::Relaxed) {
                continue;
            }
            // A picture with nothing in it is how a disc says "take the last one down" -- every
            // part of it: a Blu-ray's subtitle may be two pictures (two objects), each a cue.
            for cue in cues.iter_mut().rev().take(16) {
                if cue.end > begins && cue.start < begins && matches!(cue.words, Words::Picture { .. }) {
                    *cue = Arc::new(Cue { end: begins, ..(**cue).clone() });
                }
            }
            let text = lines.into_iter().filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n");
            let words = (!text.is_empty()).then_some(Words::Text(text)).into_iter().chain(pictures);
            for words in words {
                cues.push(Arc::new(Cue { start: begins, end: begins + lasts, words }));
            }
            // What is long past is not kept: a film has thousands.
            let now = begins;
            cues.retain(|cue| cue.end > now - 30.0);
            drop(cues);
            // A film with no picture in hand to wake its application: the words, when they are.
            shared.news();
        }
    }
}

/// How many packets are waiting, for a line in a log: (pictures', sound's).
impl Player {
    pub fn backlog(&self) -> (usize, usize) {
        (self.shared.video.len(), self.shared.audio.len())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A film in AV1 is given FFmpeg's own decoder, which decodes on the hardware alone, and
    /// never dav1d, whichever FFmpeg names first; a still picture may be given dav1d.
    #[test]
    fn a_film_in_av1_is_not_given_the_software_decoder() {
        unsafe {
            let film = film_decoder(ffi::AV_CODEC_ID_AV1);
            if !film.is_null() {
                assert_eq!(CStr::from_ptr((*film).name).to_str(), Ok("av1"));
            }
            // Where FFmpeg carries dav1d it names it first: the trap this guards.
            if !ffi::avcodec_find_decoder_by_name(c"libdav1d".as_ptr()).is_null() {
                assert_eq!(CStr::from_ptr((*ffi::avcodec_find_decoder(ffi::AV_CODEC_ID_AV1)).name).to_str(), Ok("libdav1d"));
                assert!(!film.is_null(), "Spatiand's FFmpeg has both");
            }
            // Every other codec as FFmpeg names it.
            assert_eq!(film_decoder(ffi::AV_CODEC_ID_HEVC), ffi::avcodec_find_decoder(ffi::AV_CODEC_ID_HEVC));
        }
    }

    /// Spatiand's FFmpeg gives Spatiand-sound's decoders for the three codecs that carry objects; a
    /// voice with fewer than twelve channels is given FFmpeg's own for such a track.
    #[test]
    fn the_decoders_of_objects_are_the_default_and_the_own_is_named() {
        unsafe {
            for (codec, profile, objects, own) in [
                (ffi::AV_CODEC_ID_EAC3, ffi::AV_PROFILE_EAC3_DDP_ATMOS, c"spatiand_eac3", c"eac3"),
                (ffi::AV_CODEC_ID_TRUEHD, ffi::AV_PROFILE_TRUEHD_ATMOS, c"spatiand_truehd", c"truehd"),
                (ffi::AV_CODEC_ID_DTS, ffi::AV_PROFILE_DTS_HD_MA_X, c"spatiand_dca", c"dca"),
            ] {
                // The system's FFmpeg, in development, has none of them.
                if ffi::avcodec_find_decoder_by_name(objects.as_ptr()).is_null() {
                    return;
                }
                assert_eq!(CStr::from_ptr((*ffi::avcodec_find_decoder(codec)).name), objects);
                let mut track: ffi::AVCodecParameters = std::mem::zeroed();
                track.codec_id = codec;
                track.profile = profile as c_int;
                assert_eq!(crate::objects::own(&track).map(|c| CStr::from_ptr((*c).name)), Some(own));
                track.profile = ffi::AV_PROFILE_UNKNOWN;
                assert!(crate::objects::own(&track).is_none() && crate::objects::decoder(&track).is_none());
            }
        }
    }

    /// The first picture of a file as the player makes it ready to draw (`settle`), and the
    /// red, green and blue the screen makes of it a third and two thirds across and halfway down,
    /// and five sixths across.
    fn drawn_colours(path: &std::path::Path) -> Option<(Pixels, [[f32; 3]; 3])> {
        crate::still::opened_with(crate::still::file_name(path)?, &[], |format| unsafe {
            let index = ffi::av_find_best_stream(format, ffi::AVMEDIA_TYPE_VIDEO, -1, -1, ptr::null_mut(), 0);
            let stream = *(*format).streams.add(index.max(0) as usize);
            let (decoder, _) = open_decoder(stream, false).ok()?;
            let (mut packet, mut frame) = (ffi::av_packet_alloc(), ffi::av_frame_alloc());
            let mut got = false;
            while !got && ffi::av_read_frame(format, packet) >= 0 {
                if (*packet).stream_index == index {
                    ffi::avcodec_send_packet(decoder.context, packet);
                    got = ffi::avcodec_receive_frame(decoder.context, frame) >= 0;
                }
                ffi::av_packet_unref(packet);
            }
            ffi::av_packet_free(&mut packet);
            // A decoder on many threads gives its first picture back only when it is drained.
            if !got {
                ffi::avcodec_send_packet(decoder.context, ptr::null());
                got = ffi::avcodec_receive_frame(decoder.context, frame) >= 0;
            }
            let mut scaler = ptr::null_mut();
            let settled = if got { settle(frame, colour_of(frame), &mut scaler) } else { None };
            ffi::av_frame_free(&mut frame);
            ffi::sws_freeContext(scaler);
            let (held, pixels, colour) = settled?;
            let picture = Picture { frame: held, pixels, width: (*held).width as u32, height: (*held).height as u32, time: 0.0, colour, fields: false, serial: 0, #[cfg(target_os = "android")] image: None };
            let (matrix, offset) = crate::screen::conversion(colour);
            let at = |x: usize, y: usize| {
                let sample = |plane: usize, x: usize, y: usize| {
                    let (bytes, stride) = picture.plane(plane);
                    bytes[y * stride + x] as f32 / 255.0
                };
                let yuv = glam::Vec3::new(sample(0, x, y), sample(1, x / 2, y / 2), sample(2, x / 2, y / 2));
                let rgb = matrix * (yuv - offset) * 255.0;
                [rgb.x, rgb.y, rgb.z]
            };
            let (w, h) = (picture.width as usize, picture.height as usize);
            Some((pixels, [at(w / 6, h / 2), at(w / 2, h / 2), at(w * 5 / 6, h / 2)]))
        })
    }

    /// A picture whose numbers swscale moves to another layout -- a 4:4:4 or 4:2:2 JPEG, a PNG
    /// -- keeps its colours: its black is black and its white white. Made broadcast's 16 to 235
    /// by swscale and drawn as the whole range, as the frame said it was, they were a dark grey
    /// and a dim white: a song's cover washed out while it played.
    #[test]
    fn a_picture_converted_for_the_screen_keeps_its_black_and_white() {
        let Some(ffmpeg) = ["/usr/bin/ffmpeg", "/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"].iter().map(std::path::PathBuf::from).find(|p| p.exists()) else {
            eprintln!("no ffmpeg program to make the pictures with: not tried");
            return;
        };
        let dir = std::env::temp_dir().join(format!("spatiand-player-colours-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _gone = Gone(dir.clone());
        // Black, white and a strong blue (40, 70, 220), side by side.
        let thirds = "color=c=black:s=96x96[a];color=c=white:s=96x96[b];color=c=0x2846dc:s=96x96[c];[a][b][c]hstack=inputs=3";
        for (name, layout) in [("444.jpg", "yuvj444p"), ("422.jpg", "yuvj422p"), ("thirds.png", "rgb24"), ("grey.png", "gray")] {
            let out = std::process::Command::new(&ffmpeg)
                .args(["-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", thirds, "-frames:v", "1", "-q:v", "1", "-pix_fmt", layout, name])
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let (pixels, [black, white, blue]) = drawn_colours(&dir.join(name)).expect(name);
            assert_eq!(pixels, Pixels::Planar420, "{name}");
            let near = |got: [f32; 3], want: [f32; 3], by: f32| got.iter().zip(want).all(|(g, w)| (g - w).abs() <= by);
            assert!(near(black, [0.0; 3], 4.0), "{name}: black came out {black:?}");
            assert!(near(white, [255.0; 3], 4.0), "{name}: white came out {white:?}");
            if name != "grey.png" {
                // A colour through 4:2:0 and back, as near as that allows.
                assert!(near(blue, [40.0, 70.0, 220.0], 14.0), "{name}: blue came out {blue:?}");
            }
        }
    }

    /// **A test's folder, taken away when the test ends**, passed or failed. Declared before
    /// the player that opens a file in it, it goes after the player has closed it: on the share,
    /// a file taken away while it is open is kept as `.nfs...`, and its folder with it -- six
    /// folders of these tests were left after every run (2026-12-24).
    struct Gone(std::path::PathBuf);

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A file made by the system's ffmpeg program with these arguments, as `name` in a folder of
    /// the test's own (`test`); `None`, said, where there is no ffmpeg program to make it.
    fn made(test: &str, name: &str, args: &[&str]) -> Option<std::path::PathBuf> {
        let Some(ffmpeg) = ["/usr/bin/ffmpeg", "/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"].iter().map(std::path::PathBuf::from).find(|p| p.exists()) else {
            eprintln!("{test}: no ffmpeg program to make the film with: not tried");
            return None;
        };
        let dir = std::env::temp_dir().join(format!("spatiand-player-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = std::process::Command::new(&ffmpeg).args(["-nostdin", "-y", "-loglevel", "error"]).args(args).arg(name).current_dir(&dir).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        Some(dir.join(name))
    }

    fn open(path: &std::path::Path, heard: Heard) -> Player {
        let name = crate::still::file_name(path).unwrap();
        Player::open_named(name, &path.display().to_string(), &[], heard).unwrap()
    }

    /// Played on, asked for its picture as a window is, for `seconds` or until it has ended;
    /// where it was then, and when it ended, if it did.
    fn play_for(player: &mut Player, seconds: f64) -> (f64, Option<f64>) {
        let started = Instant::now();
        while started.elapsed().as_secs_f64() < seconds {
            player.picture();
            if player.ended() {
                return (player.position(), Some(started.elapsed().as_secs_f64()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (player.position(), None)
    }

    /// A file of sound alone with nowhere for its sound to go -- no output to open, or the
    /// output gone (PipeWire stopped, the room's socket closed) -- plays on by the wall, and ends
    /// at its end. With no output it stood at nought and never ended; with the output gone, the
    /// whole file was read at once, sound with nowhere to go being dropped, and it ended at once
    /// -- its source told it had been watched to the end.
    #[test]
    fn sound_alone_with_nowhere_to_go_keeps_time_by_the_wall() {
        let Some(song) = made("unheard", "tone.flac", &["-f", "lavfi", "-i", "sine=frequency=440:duration=2.5"]) else { return };
        let _gone = Gone(song.parent().unwrap().to_path_buf());
        for heard in ["none", "gone"] {
            let asked = Instant::now();
            let mut player = open(&song, if heard == "none" { Heard::Nowhere } else { Heard::Unpulled });
            if heard == "gone" {
                player.shared.sound.as_ref().expect("a voice").unplug();
            }
            let opened = Instant::now();
            let (at, ended) = play_for(&mut player, 1.0);
            assert!(ended.is_none(), "{heard}: ended after {ended:?} s");
            // As long as it really was: on a busy machine a second is asked for and more goes by.
            let (least, most) = (opened.elapsed().as_secs_f64() - 0.3, asked.elapsed().as_secs_f64());
            assert!((least..=most).contains(&at), "{heard}: at {at:.2} s, {most:.2} s after it was asked for");
            let (at, ended) = play_for(&mut player, 3.0);
            assert!(ended.is_some(), "{heard}: not ended, at {at:.2} s");
            let whole = asked.elapsed().as_secs_f64();
            assert!(whole > 2.4, "{heard}: ended {whole:.2} s after it was asked for");
        }
    }

    /// PipeWire stopped and started while a film plays: it goes on by the wall meanwhile, and is heard again from
    /// where it is then. It was heard no more, until it was opened again.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_film_goes_on_without_pipewire_and_is_heard_again_when_it_is_back() {
        use spatiand_pipewire::made_up::PipeWire;
        let Some(song) = made("pipewire", "tone.flac", &["-f", "lavfi", "-i", "sine=frequency=440:duration=30"]) else { return };
        let _gone = Gone(song.parent().unwrap().to_path_buf());
        let Some(mut pipewire) = PipeWire::made_up() else { return };
        let client = Arc::new(spatiand_pipewire::Client::start(pipewire.options()).expect("a thread"));
        OVER.set(Some(client.clone()));
        let mut player = open(&song, Heard::MadeUp);
        let join = |pipewire: &PipeWire| pipewire.join("spatiand-media:output_MONO", "speaker:playback_FL");
        join(&pipewire);
        let heard = |player: &Player| player.shared.sound.as_ref().is_some_and(|sound| sound.alive());
        // How far the film is from where it was as this began, against the time gone by.
        let mut goes_on = |player: &mut Player, seconds: f64, what: &str| {
            let (from, since) = (player.position(), Instant::now());
            let (mut at, mut worst) = (from, 0f64);
            while since.elapsed().as_secs_f64() < seconds {
                let now = player.position();
                // Back is by as much as it takes until the first of it is heard, as after any move.
                assert!(now > at - 0.5, "{what}: from {at:.3} back to {now:.3}");
                worst = worst.max((now - from - since.elapsed().as_secs_f64()).abs());
                at = now;
                std::thread::sleep(Duration::from_millis(5));
            }
            println!("{what}: {worst:.3} s from the time gone by at the worst");
            worst
        };
        play_for(&mut player, 0.5);
        assert!(heard(&player) && goes_on(&mut player, 1.0, "heard") < 0.06);
        pipewire.stop();
        assert!(goes_on(&mut player, 1.0, "without") < 0.06);
        assert!(!heard(&player));
        pipewire.start();
        join(&pipewire);
        assert!(goes_on(&mut player, 1.5, "again") < 0.5);
        assert!(heard(&player) && player.shared.sound.as_ref().unwrap().time(player.shared.serial.load(Ordering::Relaxed)).is_some(), "it is not heard again");
        OVER.set(None);
    }

    thread_local! {
        /// How late the decoders' threads of a film that is opened here begin.
        pub static LATE: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
    }

    /// A film closed as soon as it is open, on a machine so busy that its decoders' threads have not
    /// begun: its reader closed the file as it ended, and they read of it when they did begin.
    #[test]
    fn a_film_closed_before_its_decoders_have_begun_is_open_for_as_long_as_they_read_of_it() {
        let Some(film) = subtitled("closed-at-once") else { return };
        let _gone = Gone(film.parent().unwrap().to_path_buf());
        LATE.set(Some(Duration::from_millis(200)));
        drop(open(&film, Heard::Nowhere));
    }

    /// A song whose one track has no decoder -- a codec this FFmpeg does not have -- ends at once,
    /// and says why: it sat "playing" with nothing, for ever, the reader resting with its one
    /// track counted done and never reading to the end of the file.
    #[test]
    fn a_song_whose_sound_cannot_be_decoded_ends_and_says_why() {
        let Some(song) = made("undecodable", "song.mka", &["-f", "lavfi", "-i", "sine=frequency=440:duration=20", "-c:a", "pcm_s16le"]) else { return };
        let _gone = Gone(song.parent().unwrap().to_path_buf());
        let mut bytes = std::fs::read(&song).unwrap();
        let at = bytes.windows(13).position(|w| w == b"A_PCM/INT/LIT").expect("the track's codec named in the file");
        bytes[at..at + 13].copy_from_slice(b"A_XYZ/INT/LIT");
        std::fs::write(&song, &bytes).unwrap();
        let mut player = open(&song, Heard::Unpulled);
        let (_, ended) = play_for(&mut player, 3.0);
        let ended = ended.expect("the song never ended");
        assert!(ended < 1.0, "ended only after {ended:.2} s");
        let why = player.failed().expect("ended with nothing said");
        assert!(why.contains("cannot be decoded"), "{why}");
    }

    /// A song whose track's decoder opens and then fails on every packet -- sound in the file
    /// that is not what its track says it is -- ends at once, and says why: it "ended" with
    /// nothing said, the reader having read the whole file in no time with nothing made of it.
    #[test]
    fn a_song_whose_decoder_fails_on_every_packet_ends_and_says_why() {
        let Some(song) = made("failing", "song.mka", &["-f", "lavfi", "-i", "sine=frequency=440:duration=20", "-c:a", "pcm_s16le"]) else { return };
        let _gone = Gone(song.parent().unwrap().to_path_buf());
        let mut bytes = std::fs::read(&song).unwrap();
        let at = bytes.windows(13).position(|w| w == b"A_PCM/INT/LIT").expect("the track's codec named in the file");
        // FLAC, which FFmpeg has and opens with nothing more said, padded with nothing as
        // Matroska allows a name to be: every packet is PCM, in which FLAC finds no frame.
        bytes[at..at + 13].copy_from_slice(b"A_FLAC\0\0\0\0\0\0\0");
        std::fs::write(&song, &bytes).unwrap();
        let mut player = open(&song, Heard::Unpulled);
        let (_, ended) = play_for(&mut player, 3.0);
        let ended = ended.expect("the song never ended");
        assert!(ended < 1.0, "ended only after {ended:.2} s");
        let why = player.failed().expect("ended with nothing said");
        assert!(why.contains("cannot be decoded") && why.contains("every packet"), "{why}");
    }

    /// The context switches of this process's film threads so far, and how many there are.
    #[cfg(target_os = "linux")]
    fn film_switches() -> (u64, usize) {
        let (mut switches, mut threads) = (0, 0);
        for task in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
            let comm = std::fs::read_to_string(task.path().join("comm")).unwrap_or_default();
            if !comm.starts_with("film-") {
                continue;
            }
            threads += 1;
            let status = std::fs::read_to_string(task.path().join("status")).unwrap_or_default();
            for line in status.lines().filter(|l| l.contains("ctxt_switches:")) {
                switches += line.split_whitespace().last().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
            }
        }
        (switches, threads)
    }

    /// A paused film's threads -- the reader, and the decoders of its pictures, its sound and
    /// its words -- sleep until something happens, and do not wake at all while nothing does:
    /// they woke about 170 times a second, sleeping a few milliseconds at a time. And waiting so,
    /// a move, playing on and closing the film are done at once. Run in a process of its own,
    /// so the threads counted are this film's alone.
    #[test]
    fn a_paused_film_does_not_wake_and_is_moved_played_on_and_closed_at_once() {
        const ALONE: &str = "SPATIAND_TEST_PAUSED_FILM_ALONE";
        const NAME: &str = "player::tests::a_paused_film_does_not_wake_and_is_moved_played_on_and_closed_at_once";
        if std::env::var_os(ALONE).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", NAME, "--test-threads=1", "--nocapture"]).env(ALONE, "1").output().unwrap();
            let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert!(out.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        let dir = std::env::temp_dir().join(format!("spatiand-player-paused-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _gone = Gone(dir.clone());
        std::fs::write(dir.join("own.srt"), "1\n00:00:01,000 --> 00:00:03,000\none\n\n2\n00:00:12,000 --> 00:00:14,000\ntwo\n").unwrap();
        let Some(film) = made(
            "paused",
            "film.mkv",
            &[
                "-f", "lavfi", "-i", "testsrc2=s=320x180:r=25:d=30", "-f", "lavfi", "-i", "sine=frequency=440:duration=30", "-i", "own.srt",
                "-map", "0", "-map", "1", "-map", "2", "-c:v", "mpeg4", "-c:a", "flac", "-c:s", "srt",
            ],
        ) else {
            return;
        };
        let _gone = Gone(film.parent().unwrap().to_path_buf());
        let mut player = open(&film, Heard::Unpulled);
        let sound = player.shared.sound.clone().expect("a voice");
        // Heard as an output hears it, a hundredth of a second at a time.
        let play = |player: &mut Player, until: &dyn Fn(&mut Player) -> bool, most: Duration| -> Duration {
            let started = Instant::now();
            while started.elapsed() < most && !until(player) {
                sound.pull(0.01, Instant::now());
                player.picture();
                std::thread::sleep(Duration::from_millis(10));
            }
            started.elapsed()
        };
        play(&mut player, &|_| false, Duration::from_secs(1));
        player.set_paused(true);
        // What was on its way is made, and every thread comes to rest.
        std::thread::sleep(Duration::from_millis(700));

        #[cfg(target_os = "linux")]
        {
            let (before, threads) = film_switches();
            assert!(threads >= 4, "{threads} film threads: the reader and three decoders were expected");
            std::thread::sleep(Duration::from_secs(2));
            let (after, _) = film_switches();
            assert_eq!(after - before, 0, "the paused film's {threads} threads woke {} times in two seconds", after - before);
        }

        // Moved while every thread waits: its picture there comes at once.
        let started = Instant::now();
        player.seek(12.0);
        let mut there = false;
        while started.elapsed() < Duration::from_secs(3) && !there {
            there = player.picture().0.is_some_and(|p| p.time >= 11.9 && p.time < 12.5);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(there && started.elapsed() < Duration::from_millis(1500), "the picture at 12 s took {:.2} s", started.elapsed().as_secs_f64());
        assert!(player.paused());

        // Played on from there: the film goes on at once.
        player.set_paused(false);
        let took = play(&mut player, &|p| p.position() > 12.3, Duration::from_secs(3));
        assert!(player.position() > 12.3 && took < Duration::from_millis(1500), "at {:.2} s {:.2} s after playing on", player.position(), took.as_secs_f64());

        // Closed while paused and waiting: every thread ends, and the closing does not wait for
        // the second it gives a thread that does not.
        player.set_paused(true);
        std::thread::sleep(Duration::from_millis(300));
        let started = Instant::now();
        drop(player);
        assert!(started.elapsed() < Duration::from_millis(500), "closing took {:.2} s", started.elapsed().as_secs_f64());
        #[cfg(target_os = "linux")]
        assert_eq!(film_switches().1, 0, "film threads were left behind");
    }

    /// When the next picture is due is said while a film plays, by the clock its pictures are
    /// taken by -- the next within a picture's time, the last of those in hand no sooner and
    /// within as many --, so that an application waits for it rather than looking every few
    /// milliseconds; nothing is said paused, nor before the first picture after a move is shown.
    #[test]
    fn the_time_of_the_next_picture_is_said_while_a_film_plays() {
        let Some(film) = made(
            "due",
            "film.mkv",
            &["-f", "lavfi", "-i", "testsrc2=s=320x180:r=25:d=10", "-f", "lavfi", "-i", "sine=frequency=440:duration=10", "-map", "0", "-map", "1", "-c:v", "mpeg4", "-c:a", "flac"],
        ) else {
            return;
        };
        let _gone = Gone(film.parent().unwrap().to_path_buf());
        let mut player = open(&film, Heard::Unpulled);
        let sound = player.shared.sound.clone().expect("a voice");
        let mut said = Vec::new();
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(2) {
            sound.pull(0.01, Instant::now());
            player.picture();
            if let (Some(first), Some(last)) = (player.picture_in(false), player.picture_in(true)) {
                said.push((first, last));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // Twenty-five pictures a second, four in hand at most.
        assert!(said.len() > 50, "the next picture's time said {} times in two seconds of playing", said.len());
        let picture = Duration::from_millis(40);
        assert!(
            said.iter().all(|(first, last)| *first <= picture + Duration::from_millis(5) && last >= first && *last <= picture * 4 + Duration::from_millis(5)),
            "{said:?}"
        );
        player.set_paused(true);
        assert_eq!((player.picture_in(false), player.picture_in(true)), (None, None), "said while paused");
        player.set_paused(false);
        player.seek(5.0);
        assert_eq!(player.picture_in(false), None, "said before the picture after the move was shown");
        drop(player);
    }

    /// **What no time can be said for is told when it comes** ([`Player::on_news`]), once for each
    /// time it was asked: a film's first picture, which `picture_in` cannot say the time of; and
    /// the end's time is said ([`Player::over_in`]) once only the sound is left to be heard, and the
    /// film is over by then -- SpatiReel looked every 8 ms for both. A song with nowhere for its
    /// sound to go says its end by the wall.
    #[test]
    fn what_has_no_time_is_told_when_it_comes_and_the_end_is_said() {
        let Some(film) = made(
            "news",
            "film.mkv",
            &["-f", "lavfi", "-i", "testsrc2=s=320x180:r=25:d=1.5", "-f", "lavfi", "-i", "sine=frequency=440:duration=1.5", "-map", "0", "-map", "1", "-c:v", "mpeg4", "-c:a", "flac"],
        ) else {
            return;
        };
        let _gone = Gone(film.parent().unwrap().to_path_buf());
        let mut player = open(&film, Heard::Unpulled);
        let told = Arc::new(AtomicU64::new(0));
        let counter = told.clone();
        player.on_news(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        // Its first picture not shown yet: no time to say, and told when it comes.
        assert_eq!(player.picture_in(false), None);
        let until = Instant::now() + Duration::from_secs(5);
        while told.load(Ordering::Relaxed) == 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(told.load(Ordering::Relaxed), 1, "told of the first picture");
        // Nothing more unasked, though the decoder makes more meanwhile.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(told.load(Ordering::Relaxed), 1, "told again unasked");
        // Played on: the end's time said once only the sound is left, and the film over by then.
        let sound = player.shared.sound.clone().expect("a voice");
        let started = Instant::now();
        let mut said = None;
        while started.elapsed() < Duration::from_secs(8) && !player.ended() {
            sound.pull(0.01, Instant::now());
            player.picture();
            if said.is_none() {
                said = player.over_in().map(|left| started.elapsed() + left);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let over = started.elapsed();
        assert!(player.ended(), "not over in {over:?}");
        let due = said.expect("the end's time never said");
        assert!(due <= over + Duration::from_millis(100), "the end said for {due:?}, over at {over:?}");
        drop(player);
        // A song heard nowhere: its end by the wall, from the start.
        let Some(song) = made("news-song", "tone.flac", &["-f", "lavfi", "-i", "sine=frequency=440:duration=1.5"]) else { return };
        let _gone = Gone(song.parent().unwrap().to_path_buf());
        let player = open(&song, Heard::Nowhere);
        let left = player.over_in().expect("the end of a song heard nowhere said");
        assert!(left > Duration::from_millis(1000) && left <= Duration::from_millis(1500), "{left:?}");
        drop(player);
    }

    /// **Past the film's time and the output not yet done with the last of its sound, the end is
    /// told when it is** (the review of the one voice, 2026-12-24): its time said by the sound
    /// heard through had passed, the output still had the last of it (`Sound::empty`), and
    /// [`Player::over_in`] said 8 ms, again and again, until it had. Now it says nothing then, and
    /// the application is told ([`Player::on_news`]) as the output takes the last of it.
    #[test]
    fn the_end_waited_for_the_output_is_told_when_it_has_taken_the_last_of_the_sound() {
        let Some(song) = made("drained", "tone.flac", &["-f", "lavfi", "-i", "sine=frequency=440:duration=1.5"]) else { return };
        let _gone = Gone(song.parent().unwrap().to_path_buf());
        let mut player = open(&song, Heard::Unpulled);
        let told = Arc::new(AtomicU64::new(0));
        let counter = told.clone();
        player.on_news(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        let sound = player.shared.sound.clone().expect("a voice");
        // Heard as an output hears it, until everything is decoded and only what waits is left.
        let until = Instant::now() + Duration::from_secs(8);
        while !player.shared.audio_out.load(Ordering::Relaxed) && Instant::now() < until {
            sound.pull(0.01, Instant::now());
            player.picture();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(player.shared.audio_out.load(Ordering::Relaxed), "never all decoded");
        assert!(!sound.empty(), "nothing left waiting for the output");
        // The output held up: the film's time goes past what it has heard through.
        let held = Instant::now() + Duration::from_secs(2);
        while player.over_in().is_some_and(|left| left > Duration::from_millis(8)) && Instant::now() < held {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(50));
        assert!(!player.ended());
        let before = told.load(Ordering::Relaxed);
        assert_eq!(player.over_in(), None, "looked at again in a moment, until the output has the last of it");
        // The output takes the rest: told, and over.
        sound.pull(1.0, Instant::now());
        assert_eq!(told.load(Ordering::Relaxed), before + 1, "not told when the output had the last of it");
        assert!(player.ended());
        drop(player);
    }

    /// A web server for `file` that gives no more than its first `given` bytes, whatever is
    /// asked: past them it holds the connection and says nothing, as a server that has stalled.
    fn stalling(file: &std::path::Path, given: usize) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/song.wav", listener.local_addr().unwrap());
        let whole = Arc::new(std::fs::read(file).unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (Ok(mut stream), whole) = (stream, whole.clone()) else { continue };
                std::thread::spawn(move || {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if stream.read(&mut byte).unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
                    let range = head.lines().find_map(|l| l.strip_prefix("range: bytes=")).and_then(|r| r.trim().split_once('-'));
                    let last = whole.len() - 1;
                    let from = range.and_then(|(from, _)| from.parse::<usize>().ok()).unwrap_or(0).min(last);
                    let to = range.and_then(|(_, to)| to.parse::<usize>().ok()).unwrap_or(last).min(last);
                    let reply = format!("HTTP/1.1 206 Partial Content\r\nContent-Type: audio/wav\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {from}-{to}/{}\r\nContent-Length: {}\r\n\r\n", whole.len(), to + 1 - from);
                    let _ = stream.write_all(reply.as_bytes());
                    let _ = stream.write_all(&whole[from..(to + 1).min(given).max(from)]);
                    if to >= given {
                        std::thread::sleep(Duration::from_secs(12));
                    }
                });
            }
        });
        address
    }

    /// While the network gives nothing, the film is where the last of its sound heard ends: it
    /// goes on when more comes. The sound's clock ran on through a stall, and the place kept for
    /// the buddy -- every ten seconds, and when the film is closed -- was the stall's length
    /// past what they had heard.
    #[test]
    fn a_film_starved_of_its_sound_stands_where_the_sound_ran_out() {
        // Twenty seconds of sound, 16 000 bytes a second, of which the server gives six: more
        // than FFmpeg reads to see what the file is.
        let Some(song) = made("starved", "song.wav", &["-f", "lavfi", "-i", "sine=frequency=440:duration=20:sample_rate=8000"]) else { return };
        let _gone = Gone(song.parent().unwrap().to_path_buf());
        let address = stalling(&song, 44 + 6 * 16_000);
        let mut player = Player::open_named(CString::new(address.as_str()).unwrap(), &address, &[], Heard::Unpulled).unwrap();
        
        let sound = player.shared.sound.clone().expect("a voice");
        // Heard as an output hears it, a hundredth of a second at a time, for nine seconds.
        let started = Instant::now();
        let mut most: f64 = 0.0;
        while started.elapsed() < Duration::from_secs(9) {
            sound.pull(0.01, Instant::now());
            player.picture();
            most = most.max(player.position());
            std::thread::sleep(Duration::from_millis(10));
        }

        let at = player.position();
        assert!(most < 6.15, "the film ran on to {most:.2} s on six seconds of sound");
        assert!(at > 5.7, "the film stood at {at:.2} s, short of the six seconds heard");
    }

    /// A film of twelve seconds with a subtitle track of its own, its second line from four
    /// seconds to nine, and no sound: its time is the wall's.
    fn subtitled(test: &str) -> Option<std::path::PathBuf> {
        let dir = std::env::temp_dir().join(format!("spatiand-player-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("own.srt"), "1\n00:00:01,000 --> 00:00:03,000\none\n\n2\n00:00:04,000 --> 00:00:09,000\ntwo\n\n3\n00:00:10,000 --> 00:00:11,000\nthree\n").unwrap();
        made(test, "film.mkv", &["-f", "lavfi", "-i", "testsrc2=s=320x180:r=25:d=12", "-i", "own.srt", "-map", "0", "-map", "1", "-c:v", "mpeg4", "-c:s", "srt"])
    }

    /// Choosing a subtitle track leaves the film where it is, and the line being said is on show.
    /// The film was moved back four seconds with the reader -- which goes back for the line begun
    /// before now -- and played those four seconds again.
    #[test]
    fn choosing_a_subtitle_track_keeps_the_films_place() {
        let Some(film) = subtitled("words-track") else { return };
        let _gone = Gone(film.parent().unwrap().to_path_buf());
        let mut player = open(&film, Heard::Out);
        player.seek(6.0);
        let (at, _) = play_for(&mut player, 1.0);
        assert!(at > 6.5, "at {at:.2} s a second after the move to 6 s");
        player.set_subtitle(Some(0));
        let started = Instant::now();
        let (mut least, mut said) = (f64::MAX, Vec::new());
        while started.elapsed() < Duration::from_millis(1500) {
            player.picture();
            least = least.min(player.position());
            said = player.subtitles(player.position()).iter().map(|cue| format!("{:?}", cue.words)).collect();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(least > at - 0.1, "back to {least:.2} s from {at:.2} s");
        assert_eq!(said, [format!("{:?}", Words::Text("two".into()))], "at {:.2} s", player.position());
    }

    /// A film's own subtitles are those at the time asked for, not where the film is: the
    /// buddy's "Subtitles later" and "earlier" move them as they move a file's beside the film.
    #[test]
    fn a_films_own_subtitles_are_had_at_the_time_asked_for() {
        let Some(film) = subtitled("words-late") else { return };
        let _gone = Gone(film.parent().unwrap().to_path_buf());
        let mut player = open(&film, Heard::Out);
        player.seek(4.5);
        player.set_subtitle(Some(0));
        let (at, _) = play_for(&mut player, 1.0);
        let said = |at: f64| player.subtitles(at).iter().map(|cue| format!("{:?}", cue.words)).collect::<Vec<_>>();
        let words = |text: &str| vec![format!("{:?}", Words::Text(text.into()))];
        assert_eq!(said(at), words("two"), "at {at:.2} s");
        // Some seconds later than the film: its first line, read when the track was chosen; and
        // some earlier, between its second line and its third.
        assert_eq!(said(2.0), words("one"), "at {at:.2} s, asked for 2 s");
        assert!(said(9.5).is_empty(), "at {at:.2} s, asked for 9.5 s");
    }

    /// A film with Atmos or DTS:X is heard in 7.1.4, with sound overhead, after a move too, and keeps time.
    /// `SPATIAND_SOUND_FILM` names one of 40 seconds or more, or several as PATH has its folders: no
    /// sample is kept here.
    #[test]
    fn a_film_with_objects_is_heard_overhead() {
        let Some(films) = std::env::var_os("SPATIAND_SOUND_FILM") else {
            eprintln!("not run: SPATIAND_SOUND_FILM names no film");
            return;
        };
        for film in std::env::split_paths(&films) {
            let mut player = open(&film, Heard::Unpulled);
            let sound = player.shared.sound.clone().unwrap();
            assert_eq!((player.info().audio[0].heard, sound.channels()), (12, 12));
            for at in [15.0, 30.0] {
                player.seek(at);
                let started = Instant::now();
                let mut overhead = 0f32;
                while started.elapsed() < Duration::from_secs(4) {
                    let heard = sound.pull(0.01, Instant::now());
                    overhead = heard.chunks(12).flat_map(|c| &c[8..]).fold(overhead, |most, s| most.max(s.abs()));
                    player.picture();
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(overhead > 0.001, "nothing overhead from {at} s");
                let now = player.position();
                assert!(now > at + 1.0 && now < at + 4.5, "at {now:.2} s, four seconds after {at} s");
            }
            assert_eq!(player.failed(), None);
        }
    }

    /// A track with objects chosen while the sound's thread waits for a packet -- the film has ended, or
    /// its server is slow -- is heard overhead too: its decoder was opened for the voice there had been
    /// before the wait, two channels, and was FFmpeg's own to the track's end.
    #[test]
    fn a_track_with_objects_chosen_at_a_films_end_is_heard_overhead() {
        let Some(films) = std::env::var_os("SPATIAND_SOUND_FILM") else {
            eprintln!("not run: SPATIAND_SOUND_FILM names no film");
            return;
        };
        for film in std::env::split_paths(&films) {
            let named = film.display().to_string();
            let Some(film) = made("chosen", "tracks.mkv", &[
                "-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-ss", "20", "-t", "3", "-i", &named,
                "-map", "0:a", "-map", "1:a:0", "-ac:a:0", "2", "-c:a:0", "flac", "-c:a:1", "copy",
                "-disposition:a:0", "default", "-disposition:a:1", "0",
            ]) else { return };
            let _gone = Gone(film.parent().unwrap().to_path_buf());
            let mut player = open(&film, Heard::Unpulled);
            assert_eq!(player.info().audio.iter().map(|t| t.heard).collect::<Vec<_>>(), [2, 12], "{named}");
            assert_eq!(player.info().audio_playing, Some(0), "{named}");
            let hear = |player: &mut Player, until: &dyn Fn(&Player) -> bool| {
                let (sound, started) = (player.shared.sound.clone().unwrap(), Instant::now());
                let mut overhead = 0f32;
                while started.elapsed() < Duration::from_secs(20) && !until(player) {
                    let heard = sound.pull(0.01, Instant::now());
                    if sound.channels() == 12 {
                        overhead = heard.chunks(12).flat_map(|c| &c[8..]).fold(overhead, |most, s| most.max(s.abs()));
                    }
                    player.picture();
                    std::thread::sleep(Duration::from_millis(10));
                }
                overhead
            };
            hear(&mut player, &|player| player.ended());
            assert!(player.ended(), "{named}");
            player.set_audio(1);
            // The last quarter of a second, by the decoder that is made now, and from the start with it.
            let chosen = Instant::now();
            hear(&mut player, &|_| chosen.elapsed() > Duration::from_millis(400));
            player.seek(0.5);
            let overhead = hear(&mut player, &|player| player.position() > 2.0);
            assert!(overhead > 0.001, "nothing overhead in {named}");
        }
    }

    /// A sound track chosen with more channels than the one before is heard with all of them:
    /// its voice is made again for them. It kept the first track's two, and a 5.1 track was
    /// mixed down to the front pair.
    #[test]
    fn a_track_of_more_channels_is_heard_with_all_of_them() {
        let Some(film) = made("tracks", "tracks.mka", &[
            "-f", "lavfi", "-i", "sine=frequency=440:duration=6", "-f", "lavfi", "-i", "sine=frequency=220:duration=6",
            "-filter_complex", "[0]aformat=channel_layouts=stereo[a];[1]aformat=channel_layouts=5.1[b]",
            "-map", "[a]", "-map", "[b]", "-c:a", "flac",
        ]) else { return };
        let _gone = Gone(film.parent().unwrap().to_path_buf());
        let mut player = open(&film, Heard::Unpulled);
        let channels = |player: &Player| player.shared.sound.as_ref().map(|s| s.channels());
        assert_eq!(player.info().audio.iter().map(|t| t.channels).collect::<Vec<_>>(), [2, 6]);
        assert_eq!(channels(&player), Some(2));
        // A second in, as the buddy chooses it from the menu.
        let sound = player.shared.sound.clone().unwrap();
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(1) {
            sound.pull(0.01, Instant::now());
            player.picture();
            std::thread::sleep(Duration::from_millis(10));
        }
        let before = player.position();
        player.set_audio(1);
        assert_eq!(channels(&player), Some(6));
        assert!((player.position() - before).abs() < 0.1, "moved from {before:.2} s to {:.2} s", player.position());
        // And its sound comes, six channels a frame, to be heard.
        let sound = player.shared.sound.clone().unwrap();
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(1500) {
            sound.pull(0.01, Instant::now());
            player.picture();
            std::thread::sleep(Duration::from_millis(10));
        }
        let at = player.position();
        assert!(at > before + 1.0, "at {at:.2} s after a second and a half of the 5.1 track from {before:.2} s");
        player.set_audio(0);
        assert_eq!(channels(&player), Some(2));
    }

    /// A film moved is where it was moved to from the moment it is asked, not once its reader has
    /// made the move: until then the sound's clock still told the old place. A key for ten seconds
    /// on pressed three times went on by ten, a subtitle or sound track chosen just after a move
    /// took the film back to where it was before it, and one closed then was kept at the old place.
    #[test]
    fn a_film_moved_is_there_at_once() {
        let Some(film) = made(
            "moved",
            "film.mkv",
            &["-f", "lavfi", "-i", "testsrc2=s=320x180:r=25:d=40", "-f", "lavfi", "-i", "sine=frequency=440:duration=40", "-map", "0", "-map", "1", "-c:v", "mpeg4", "-c:a", "flac"],
        ) else {
            return;
        };
        let _gone = Gone(film.parent().unwrap().to_path_buf());
        let mut player = open(&film, Heard::Unpulled);
        let sound = player.shared.sound.clone().expect("a voice");
        let heard = |player: &mut Player, seconds: f64| {
            let started = Instant::now();
            while started.elapsed().as_secs_f64() < seconds {
                sound.pull(0.01, Instant::now());
                player.picture();
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        heard(&mut player, 1.0);
        let before = player.position();
        assert!(before > 0.5, "at {before:.2} s after a second");
        // The key pressed three times, faster than the reader moves.
        for _ in 0..3 {
            let at = player.position();
            player.seek(at + 10.0);
        }
        let at = player.position();
        assert!((at - before - 30.0).abs() < 0.2, "at {at:.2} s, three times ten seconds on from {before:.2} s");
        heard(&mut player, 0.5);
        // A track chosen just after a move.
        player.seek(5.0);
        player.set_audio(0);
        let at = player.position();
        assert!((at - 5.0).abs() < 0.2, "at {at:.2} s, moved to 5 s and its sound track chosen");
        heard(&mut player, 0.5);
        let at = player.position();
        assert!((5.0..6.0).contains(&at), "at {at:.2} s half a second after the move to 5 s");
    }

    /// A film from a server that sends it only whole, from its beginning (no `Range`): asked for a
    /// place already read past, it plays on where it is. What was left of it was read away
    /// looking for the place, and it was over: closed, its server told it had been watched to its
    /// end, its place gone. A place still to come is read on to, where the file says where it is.
    #[test]
    fn a_film_that_can_only_be_read_on_is_not_over_when_asked_to_go_back() {
        let film = ["-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=20", "-f", "lavfi", "-i", "sine=frequency=440:duration=20", "-c:v", "mpeg4", "-q:v", "1", "-g", "50", "-c:a", "aac"];
        for (name, more, ahead) in [("back.ts", &[][..], false), ("back.mkv", &[][..], true), ("back.mp4", &["-movflags", "+faststart"][..], true)] {
            let Some(film) = made("back", name, &[&film[..], more].concat()) else { return };
            let _gone = Gone(film.parent().unwrap().to_path_buf());
            let (address, _) = crate::fetch::tests::film_server(Arc::new(std::fs::read(&film).unwrap()), false);
            let mut player = Player::open_named(CString::new(address.as_str()).unwrap(), &address, &[], Heard::Nowhere).unwrap();
            play_for(&mut player, 1.5);
            player.seek(0.5);
            let (at, ended) = play_for(&mut player, 1.5);
            assert!(ended.is_none(), "{name}: over at {at:.2} s, asked back to 0.5 s: {:?}", player.failed());
            assert!((1.5..4.5).contains(&at), "{name}: at {at:.2} s, three seconds after it began and asked back to 0.5 s");
            player.seek(12.0);
            let (at, ended) = play_for(&mut player, 1.5);
            assert!(ended.is_none(), "{name}: over at {at:.2} s, asked on to 12 s: {:?}", player.failed());
            assert_eq!(at > 12.0, ahead, "{name}: at {at:.2} s, asked on to 12 s");
        }
    }

    /// What becomes of the last part of [`playlist_server`]'s playlist.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(crate) enum Last {
        /// The server has it no more: 404, and the connection kept.
        Gone,
        /// The server itself is gone: once the first part is sent, every connection is closed and
        /// no other is taken.
        Away,
        /// It is no address of a server's: what it holds is written in the playlist (`data:`).
        Written,
    }

    /// A web server on this machine for a streaming playlist, `list.m3u8` in any folder, of one
    /// part of a second and a `last` one; its port. It answers one request after another on a
    /// connection, as web servers do. The parts' addresses carry a key.
    pub(crate) fn playlist_server(last: Last) -> Option<u16> {
        use std::io::{Read, Write};
        // A folder for each asking: several tests ask, at once.
        static ASKED: AtomicU64 = AtomicU64::new(0);
        let test = format!("playlist-{}", ASKED.fetch_add(1, Ordering::Relaxed));
        let film = made(&test, "a.ts", &["-f", "lavfi", "-i", "testsrc2=s=64x36:r=25:d=1", "-c:v", "mpeg2video"])?;
        let _gone = Gone(film.parent().unwrap().to_path_buf());
        let part = Arc::new(std::fs::read(&film).unwrap());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let away = Arc::new(AtomicBool::new(false));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if away.load(Ordering::SeqCst) {
                    return;
                }
                let (Ok(mut stream), part, away) = (stream, part.clone(), away.clone()) else { continue };
                std::thread::spawn(move || loop {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if stream.read(&mut byte).unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    if away.load(Ordering::SeqCst) {
                        return;
                    }
                    let head = String::from_utf8_lossy(&head).to_string();
                    let last_part = if last == Last::Written { "data:video/mp2t,written.ts" } else { "/stream/6E3A9F1C/gone.ts?api_key=K3Y" };
                    let list = format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\n/stream/6E3A9F1C/a.ts?api_key=K3Y\n#EXTINF:1,\n{last_part}\n#EXT-X-ENDLIST\n");
                    let path = head.split_whitespace().nth(1).unwrap_or("");
                    let (status, kind, body) = match path {
                        path if path.contains("list.m3u8") => ("200 OK", "application/vnd.apple.mpegurl", list.as_bytes()),
                        path if path.contains("/a.ts") => ("200 OK", "video/mp2t", &part[..]),
                        _ => ("404 Not Found", "text/plain", &b""[..]),
                    };
                    let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes());
                    let _ = stream.write_all(body);
                    if last == Last::Away && path.contains("/a.ts") {
                        away.store(true, Ordering::SeqCst);
                        // The one who takes connections is waiting for one: this lets it go, and
                        // the port with it.
                        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
                    }
                });
            }
        });
        Some(port)
    }

    /// This test of this program's, `name`, run again in a process of its own with `variable`
    /// set to `value`: how it ended, and all it wrote.
    pub(crate) fn alone(name: &str, variable: &str, value: &str) -> (bool, String) {
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name, "--test-threads=1", "--nocapture"]).env(variable, value).output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    /// Plays the playlist at `address` to its end, or for three seconds.
    pub(crate) fn play_playlist(address: &str) {
        let mut player = Player::open(address).expect("the playlist opens");
        let (_, ended) = play_for(&mut player, 3.0);
        assert!(ended.is_some(), "not ended at {:.2} s", player.position());
    }

    /// A streaming playlist whose last part cannot be had -- gone from its server, or the server
    /// gone -- ends there, and one whose last part is not on a server is played over it. FFmpeg 9.1
    /// keeps one connection for all the parts, and ended the program at each of the three (two
    /// assertions in its hls.c, put right by third_party/ffmpeg/patches 0002 and 0003). In a
    /// process of its own, which that would end.
    #[test]
    fn a_playlist_whose_last_part_is_gone_ends_and_not_the_program() {
        const ALONE: &str = "SPATIAND_TEST_PLAYLIST";
        if let Ok(address) = std::env::var(ALONE) {
            return play_playlist(&address);
        }
        let mut wrong = Vec::new();
        for last in [Last::Gone, Last::Away, Last::Written] {
            let Some(port) = playlist_server(last) else { return };
            let (ended, said) = alone("player::tests::a_playlist_whose_last_part_is_gone_ends_and_not_the_program", ALONE, &format!("http://127.0.0.1:{port}/list.m3u8"));
            if !ended {
                wrong.push(format!("the last part {last:?}:\n{said}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    fn landed(target: f64) -> Landed {
        Landed { target, back: 1.0, passed: 0 }
    }

    #[test]
    fn a_seek_that_lands_on_the_key_frame_before_is_left_alone() {
        // A file with an index: the first packet is the key frame at or before the time.
        assert_eq!(landed(5.0).judge(true, Some(3.2)), Judged::Here);
        assert_eq!(landed(5.0).judge(true, Some(5.0)), Judged::Here);
        // Ticks against a float of seconds.
        assert_eq!(landed(5.0).judge(true, Some(5.04)), Judged::Here);
    }

    #[test]
    fn a_seek_that_lands_between_key_frames_is_made_again_from_further_back() {
        // A transport stream with a key frame every ten seconds, asked for 25 s: FFmpeg lands
        // a little before 25 s, and the first key frame from there is the one at 30 s.
        let mut seek = landed(25.0);
        assert_eq!(seek.judge(false, Some(24.9)), Judged::Between);
        assert_eq!(seek.judge(false, Some(24.94)), Judged::Between);
        assert_eq!(seek.judge(true, Some(30.0)), Judged::Earlier(24.0));
        assert_eq!(seek.judge(true, Some(30.0)), Judged::Earlier(23.0));
        assert_eq!(seek.judge(true, Some(30.0)), Judged::Earlier(21.0));
        assert_eq!(seek.judge(true, Some(30.0)), Judged::Earlier(17.0));
        // From 17 s the key frame at 20 s comes first: that is the place.
        assert_eq!(seek.judge(false, Some(17.0)), Judged::Between);
        assert_eq!(seek.judge(true, Some(20.0)), Judged::Here);
    }

    #[test]
    fn it_is_not_tried_for_ever() {
        // Key frames a minute apart: after sixteen seconds back the film plays from where it is.
        let mut seek = landed(100.0);
        let mut tries = Vec::new();
        loop {
            match seek.judge(true, Some(120.0)) {
                Judged::Earlier(to) => tries.push(to),
                other => {
                    assert_eq!(other, Judged::Here);
                    break;
                }
            }
        }
        assert_eq!(tries, [99.0, 98.0, 96.0, 92.0, 84.0]);
        // Near the beginning the beginning is tried once, and that is all.
        let mut seek = landed(1.5);
        assert_eq!(seek.judge(true, Some(4.0)), Judged::Earlier(0.5));
        assert_eq!(seek.judge(true, Some(4.0)), Judged::Earlier(0.0));
        assert_eq!(seek.judge(true, Some(4.0)), Judged::Here);
        // Asked for the beginning itself, and entered after its first key frame.
        let mut seek = landed(0.0);
        assert_eq!(seek.judge(true, Some(10.0)), Judged::Earlier(0.0));
        assert_eq!(seek.judge(true, Some(0.0)), Judged::Here);
    }

    #[test]
    fn a_file_that_marks_no_key_frames_or_keeps_no_times_is_played_as_it_comes() {
        let mut seek = landed(5.0);
        for _ in 0..Landed::UNMARKED {
            assert_eq!(seek.judge(false, Some(6.0)), Judged::Between);
        }
        assert_eq!(seek.judge(false, Some(6.0)), Judged::Here);
        // A key frame with no time cannot be judged.
        assert_eq!(landed(5.0).judge(true, None), Judged::Here);
    }

    #[test]
    fn a_seek_past_the_last_key_frame_goes_back_to_it() {
        // Key frames at 0 and 10 s of a film of twelve, asked for 11 s: the end is reached with
        // no key frame, which the reader judges as one that came too late.
        let mut seek = landed(11.0);
        assert_eq!(seek.judge(false, Some(11.0)), Judged::Between);
        assert_eq!(seek.judge(true, Some(f64::INFINITY)), Judged::Earlier(10.0));
        assert_eq!(seek.judge(false, Some(10.04)), Judged::Between);
        assert_eq!(seek.judge(true, Some(f64::INFINITY)), Judged::Earlier(9.0));
        assert_eq!(seek.judge(true, Some(10.0)), Judged::Here);
    }
}
