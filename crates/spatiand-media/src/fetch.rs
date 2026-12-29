//! A film on a web server, fetched the way a browser fetches one: ahead of where the demuxer is
//! reading, a stretch at a time, into memory, and handed to FFmpeg from there.
//!
//! FFmpeg's own `http:` keeps one connection open for the whole film and reads it only as fast
//! as the decoders want: most of the time the connection sits stalled, the server's sending
//! blocked on it. And whenever the demuxer jumps further than the socket's buffer -- to a sound
//! stored a few megabytes from its pictures, to an index at the end -- it closes it and asks
//! again from the new place. A server in front of cloud storage (Vibrefy reading Google Drive)
//! does badly at both: a stalled or abandoned request has had Drive read ahead for it, and
//! that is thrown away; it pulls far more than it sends, and the film stutters.
//!
//! So, as a browser does: each place the demuxer reads from (a "head" -- usually one, two for a
//! file whose sound is stored apart from its pictures) is fetched ahead by asking for exactly
//! the stretch that fills about half a minute of the film past it (`Range: bytes=a-b`), as fast
//! as the line goes, and then nothing more until half of that has been read. A request is never
//! left stalled, and is only cut short when a seek leaves it behind. What has been fetched is
//! held in memory (never on disk) while it is near where reading is, so stepping back costs
//! nothing. Paused, a film costs nothing once its half minute is in hand.
//!
//! What cannot be fetched this way is left to FFmpeg: a server that does not answer a `Range`
//! with its part of a known length, a playlist (HLS, DASH), anything not `http(s)`.

use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use spatiand_ffmpeg::ffi;

/// What is held is held in blocks of this many bytes.
const BLOCK: u64 = 64 * 1024;
/// How far ahead of reading to fetch, in the film's seconds, and within what.
const SECONDS_AHEAD: f64 = 30.0;
const LEAST_AHEAD: u64 = 8 * 1024 * 1024;
const MOST_AHEAD: u64 = 64 * 1024 * 1024;
/// While the film is being opened its pace is not known, and the demuxer jumps about -- to an
/// index at the end, back to the start -- so only this much is fetched past each place.
const OPENING_AHEAD: u64 = 1024 * 1024;
/// ...unless the demuxer reads on and on from one place, as it does an index: then each request
/// is four times what it has read there so far, up to this; and an index at the end of the file
/// is asked for to the end at once. A long film's index is tens of megabytes, and was otherwise
/// fetched a megabyte at a time, a server's wait before each.
const OPENING_MOST: u64 = 16 * 1024 * 1024;
/// The least asked for at once, once open: fewer, larger requests.
const LEAST_ASKED: u64 = 4 * 1024 * 1024;
/// What is kept behind reading, for a demuxer that steps back.
const KEPT_BEHIND: u64 = 16 * 1024 * 1024;
/// How often in a row the server may fail before reading gives up...
const TRIES: u32 = 6;
/// ...and for how long at the least: a Wi-Fi that drops for some seconds (the owner's, 2026-11-18:
/// "Host is down" for twelve seconds, and the film was stopped) is waited out, what was fetched
/// ahead playing meanwhile.
const TRIED_FOR: Duration = Duration::from_secs(60);
/// How many places at once reading is followed from.
const HEADS: usize = 3;
/// A head not read from for this long while another has been is one a seek has left.
const LEFT: Duration = Duration::from_secs(1);

/// Where the film is and how it is to be asked for.
struct Ask {
    url: String,
    /// The address as the log shows it: without what lets the fetcher in (`crate::shown`).
    shown: String,
    headers: Vec<(String, String)>,
}

/// A place reading goes on from, and when it last did.
struct Head {
    id: u64,
    /// Where it began.
    from: u64,
    at: u64,
    used: Instant,
}

/// One request under way: bytes `from..to` (exclusive), of which those before `at` are here.
struct Run {
    head: u64,
    from: u64,
    at: u64,
    to: u64,
    cancel: Arc<AtomicBool>,
}

struct State {
    blocks: HashMap<u64, (Vec<u8>, Instant)>,
    heads: Vec<Head>,
    runs: Vec<Run>,
    next_head: u64,
    /// Failures in a row, and when the server may next be asked.
    failures: u32,
    /// When the failures now counted began.
    failing_since: Option<Instant>,
    retry: Instant,
    failed: Option<String>,
    ahead: u64,
}

struct Shared {
    ask: Ask,
    size: u64,
    agent: ureq::Agent,
    state: Mutex<State>,
    changed: Condvar,
    closed: AtomicBool,
}

/// A film on a server, being fetched. Dropping it, or [`Remote::close`], stops the fetching.
pub struct Remote {
    shared: Arc<Shared>,
}

/// Whether a film at this address is one for FFmpeg's own protocols: a playlist names other
/// files to fetch, which only its demuxer knows how to.
fn playlist(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    path.ends_with(".m3u8") || path.ends_with(".m3u") || path.ends_with(".mpd")
}

/// The headers a player's options ask for, or `None` if the options say something only
/// FFmpeg's own `http:` would understand.
fn headers(options: &[(String, String)]) -> Option<Vec<(String, String)>> {
    let mut headers = Vec::new();
    for (key, value) in options {
        match key.as_str() {
            "user_agent" => headers.push(("User-Agent".to_string(), value.clone())),
            "referer" => headers.push(("Referer".to_string(), value.clone())),
            "cookies" => headers.push(("Cookie".to_string(), value.trim_end_matches(['\r', '\n']).replace('\n', "; "))),
            "headers" => {
                for line in value.split("\r\n").flat_map(|l| l.split('\n')) {
                    if let Some((name, value)) = line.split_once(':') {
                        headers.push((name.trim().to_string(), value.trim().to_string()));
                    }
                }
            }
            _ => return None,
        }
    }
    Some(headers)
}

/// One header of an answer, if it is there and readable as text.
fn header<'a>(response: &'a ureq::http::Response<ureq::Body>, name: &str) -> Option<&'a str> {
    response.headers().get(name).and_then(|value| value.to_str().ok())
}

impl Shared {
    #[allow(clippy::result_large_err)]
    fn get(&self, from: u64, to: u64) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        let range = format!("bytes={from}-{}", to - 1);
        let headers: Vec<(&str, &str)> =
            std::iter::once(("Range", range.as_str())).chain(self.ask.headers.iter().map(|(name, value)| (name.as_str(), value.as_str()))).collect();
        let mut request = self.agent.get(&self.ask.url);
        // Each header once, the last word on it kept: ureq 2's `set` replaced a header, where
        // ureq 3's `header` adds another of the same name.
        for (at, (name, value)) in headers.iter().enumerate() {
            if !headers[at + 1..].iter().any(|(later, _)| later.eq_ignore_ascii_case(name)) {
                request = request.header(*name, *value);
            }
        }
        request.call()
    }

    fn block_len(&self, block: u64) -> usize {
        BLOCK.min(self.size.saturating_sub(block * BLOCK)) as usize
    }

    /// Whether `block` is here, or on its way in a request under way.
    fn covered(&self, state: &State, block: u64) -> bool {
        state.blocks.get(&block).is_some_and(|(data, _)| data.len() == self.block_len(block))
            || state.runs.iter().any(|run| run.at <= block * BLOCK && block * BLOCK < run.to)
    }

    /// Where what is here or coming, from `at` on without a gap, ends; and the next block past
    /// that gap that is here (where asking stops).
    fn reach(&self, state: &State, at: u64) -> (u64, u64) {
        let last = self.size.div_ceil(BLOCK);
        let mut block = at / BLOCK;
        while block < last && self.covered(state, block) {
            block += 1;
        }
        let gap = block;
        let mut next = gap;
        while next < last && !self.covered(state, next) && (next - gap) * BLOCK < MOST_AHEAD {
            next += 1;
        }
        ((gap * BLOCK).min(self.size), (next * BLOCK).min(self.size))
    }

    /// Start whatever requests reading now wants, and cut short those a seek has left behind.
    fn plan(self: &Arc<Shared>, state: &mut State) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        let newest = state.heads.iter().map(|head| head.used).max();
        let Some(newest) = newest else { return };
        let left = |used: Instant| newest.duration_since(used) > LEFT;
        // A head left behind by a seek has its request cut: the line is wanted where reading is.
        let gone: Vec<u64> = state.heads.iter().filter(|head| left(head.used)).map(|head| head.id).collect();
        state.runs.retain(|run| {
            let keep = !gone.contains(&run.head);
            if !keep {
                run.cancel.store(true, Ordering::Relaxed);
            }
            keep
        });
        if Instant::now() < state.retry {
            return;
        }
        let lively: Vec<(u64, u64, u64)> = state.heads.iter().filter(|head| !left(head.used)).map(|head| (head.id, head.from, head.at)).collect();
        let shared_ahead = (state.ahead / lively.len().max(1) as u64).max(OPENING_AHEAD.min(state.ahead));
        for (id, from, at) in lively {
            let ahead = if state.ahead > OPENING_AHEAD {
                shared_ahead
            } else if self.size - at <= OPENING_MOST {
                // Near the end while opening is an index stored there: all of it, at once.
                self.size - at
            } else {
                (at.saturating_sub(from) * 4).clamp(OPENING_AHEAD, OPENING_MOST)
            };
            if state.runs.iter().any(|run| run.head == id) {
                continue;
            }
            let (have, stop) = self.reach(state, at);
            // Asked again when half of what is ahead has been read, not at every block.
            let opening = state.ahead <= OPENING_AHEAD;
            if have >= self.size || have.saturating_sub(at) >= ahead / 2 {
                continue;
            }
            let least = if opening { BLOCK } else { LEAST_ASKED };
            let to = (at + ahead).max(have + least).min(stop).min(self.size);
            if to <= have {
                continue;
            }
            // A block left part filled by a request that failed is asked for whole again.
            for block in have / BLOCK..to.div_ceil(BLOCK) {
                state.blocks.remove(&block);
            }
            let cancel = Arc::new(AtomicBool::new(false));
            state.runs.push(Run { head: id, from: have, at: have, to, cancel: cancel.clone() });
            let shared = self.clone();
            let _ = std::thread::Builder::new().name("film-fetch".into()).spawn(move || shared.run(id, have, to, cancel));
        }
    }

    /// One request: bytes `from..to`, into blocks as they come.
    fn run(self: Arc<Shared>, head: u64, from: u64, to: u64, cancel: Arc<AtomicBool>) {
        let stopped = || cancel.load(Ordering::Relaxed) || self.closed.load(Ordering::Relaxed);
        let outcome = self.get(from, to).map_err(|e| e.to_string()).and_then(|response| {
            if response.status().as_u16() != 206 {
                return Err(format!("asked for part of it, the server sent {}", response.status().as_u16()));
            }
            // A server that sends some other part than the one asked for is not believed.
            let begins = header(&response, "Content-Range").and_then(|range| range.trim_start_matches("bytes").trim().split('-').next()?.parse::<u64>().ok());
            if begins != Some(from) {
                return Err(format!("asked for bytes from {from}, the server sent {:?}", header(&response, "Content-Range")));
            }
            // Unlimited, as ureq 2's `into_reader` was: the request's own length is the limit.
            let mut reader = response.into_body().into_reader().take(to - from);
            let mut chunk = vec![0u8; BLOCK as usize];
            let mut at = from;
            let mut wrote = false;
            while at < to {
                if stopped() {
                    return Ok(at);
                }
                let got = reader.read(&mut chunk).map_err(|e| e.to_string())?;
                if got == 0 {
                    return Err("the connection ended early".into());
                }
                let mut state = self.state.lock().unwrap();
                // Cut under the lock, so nothing is written once a seek has cut it.
                if stopped() {
                    return Ok(at);
                }
                let mut taken = 0;
                while taken < got {
                    let block = at / BLOCK;
                    let length = self.block_len(block);
                    let (data, used) = state.blocks.entry(block).or_insert_with(|| (Vec::with_capacity(length), Instant::now()));
                    // Another request may have filled this block already, or part of it: only
                    // what is missing is added, and the bytes passed over still count as taken.
                    let inside = (at - block * BLOCK) as usize;
                    let count = (length - inside).min(got - taken);
                    // A gap before this place is left for a request that starts there.
                    if data.len() >= inside && data.len() < inside + count {
                        wrote = true;
                        data.truncate(inside);
                        data.extend_from_slice(&chunk[taken..taken + count]);
                    }
                    *used = Instant::now();
                    taken += count;
                    at += count as u64;
                }
                if let Some(run) = state.runs.iter_mut().find(|run| Arc::ptr_eq(&run.cancel, &cancel)) {
                    run.at = at;
                }
                drop(state);
                self.changed.notify_all();
            }
            // A request that added nothing is not progress: asked again at once, it would be
            // asked again for ever.
            if wrote { Ok(at) } else { Err("it added nothing".into()) }
        });
        let mut state = self.state.lock().unwrap();
        state.runs.retain(|run| !Arc::ptr_eq(&run.cancel, &cancel));
        match outcome {
            Ok(_) => {
                state.failures = 0;
                state.failing_since = None;
            }
            Err(why) if !stopped() => {
                state.failures += 1;
                let since = *state.failing_since.get_or_insert_with(Instant::now);
                if state.failures >= TRIES && since.elapsed() >= TRIED_FOR {
                    state.failed = Some(why);
                } else {
                    log::warn!("{}: bytes {from}-{to} (for head {head}): {why}; asking again", self.ask.shown);
                    state.retry = Instant::now() + Duration::from_millis(250 << state.failures.min(4));
                }
            }
            Err(_) => {}
        }
        self.forget(&mut state);
        self.plan(&mut state);
        drop(state);
        self.changed.notify_all();
    }

    /// Let go of blocks no head will want again, the least lately used first, while more is
    /// held than reading needs.
    fn forget(&self, state: &mut State) {
        let budget = (state.ahead + KEPT_BEHIND) / BLOCK;
        if state.blocks.len() as u64 <= budget {
            return;
        }
        let ahead = state.ahead;
        let wanted = |state: &State, block: u64| {
            let at = block * BLOCK;
            state.heads.iter().any(|head| at + BLOCK > head.at && at < head.at + ahead) || state.runs.iter().any(|run| at + BLOCK > run.from && at < run.to)
        };
        let mut old: Vec<(Instant, u64)> = state.blocks.iter().filter(|(&block, _)| !wanted(state, block)).map(|(&block, (_, used))| (*used, block)).collect();
        old.sort();
        let over = state.blocks.len() as u64 - budget;
        for (_, block) in old.into_iter().take(over as usize) {
            state.blocks.remove(&block);
        }
    }

    /// Up to `into.len()` bytes from `at`, as soon as any are here; 0 at the end of the film.
    fn read(self: &Arc<Shared>, at: u64, into: &mut [u8]) -> Result<usize, String> {
        if at >= self.size || into.is_empty() {
            return Ok(0);
        }
        let block = at / BLOCK;
        let offset = (at - block * BLOCK) as usize;
        let mut state = self.state.lock().unwrap();
        // Reading here moves the head it continues, or begins one.
        let now = Instant::now();
        let near = state.ahead.max(LEAST_ASKED);
        match state.heads.iter_mut().find(|head| at + BLOCK >= head.at && at <= head.at + near) {
            Some(head) => {
                head.at = at;
                head.used = now;
            }
            None => {
                if state.heads.len() >= HEADS {
                    state.heads.sort_by_key(|head| std::cmp::Reverse(head.used));
                    state.heads.truncate(HEADS - 1);
                }
                state.next_head += 1;
                let id = state.next_head;
                state.heads.push(Head { id, from: at, at, used: now });
            }
        }
        // The same request may serve two heads that have come together: one is enough.
        state.heads.sort_by_key(|head| std::cmp::Reverse(head.used));
        let mut seen: Vec<u64> = Vec::new();
        state.heads.retain(|head| {
            let fresh = !seen.iter().any(|&other| other.abs_diff(head.at) < BLOCK);
            seen.push(head.at);
            fresh
        });
        let mut planned = false;
        loop {
            if self.closed.load(Ordering::Relaxed) {
                return Err("closed".into());
            }
            if let Some(why) = state.failed.clone() {
                return Err(why);
            }
            if let Some((data, used)) = state.blocks.get_mut(&block) {
                if data.len() > offset {
                    let count = (data.len() - offset).min(into.len());
                    into[..count].copy_from_slice(&data[offset..offset + count]);
                    *used = now;
                    if !planned {
                        self.plan(&mut state);
                    }
                    return Ok(count);
                }
            }
            self.plan(&mut state);
            planned = true;
            // Told by a request bringing bytes, ending or failing, and by the close (each under
            // the lock, after what it changed). Asking again after a failure waits for its time
            // (`plan` asks nothing before `retry`), and nothing tells of that: then until that
            // time and no longer. It looked every tenth of a second.
            let backing_off = state.runs.is_empty() && Instant::now() < state.retry;
            state = if backing_off {
                let left = state.retry.saturating_duration_since(Instant::now());
                self.changed.wait_timeout(state, left).unwrap().0
            } else {
                self.changed.wait(state).unwrap()
            };
        }
    }
}

impl Remote {
    /// Begin fetching `url`, or `None` if it is not a film this can fetch (see the module's
    /// words), in which case FFmpeg is to open it itself.
    pub fn open(url: &str, options: &[(String, String)]) -> Option<Remote> {
        if !(url.starts_with("http://") || url.starts_with("https://")) || playlist(url) || std::env::var("SPATIAND_MEDIA_FETCH").as_deref() == Ok("ffmpeg") {
            return None;
        }
        let headers = headers(options)?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(spatiand_tls::https())
            .timeout_connect(Some(Duration::from_secs(10)))
            // Each read of the socket (ureq 2's `timeout_read`), never the whole answer: a film's
            // stretch is many megabytes over a slow line.
            .timeout_per_read(Some(Duration::from_secs(30)))
            // ureq 2's default `redirects(5)`: four followed, an error at the fifth (ureq 3 left
            // to itself follows ten).
            .max_redirects(4)
            // ureq 3 would take a proxy from the environment, which ureq 2 never did.
            .proxy(None)
            .build()
            .into();
        let shown = crate::shown(url);
        let shared = Shared {
            ask: Ask { url: url.to_string(), shown: shown.clone(), headers },
            size: 0,
            agent,
            state: Mutex::new(State {
                blocks: HashMap::new(),
                heads: Vec::new(),
                runs: Vec::new(),
                next_head: 0,
                failures: 0,
                failing_since: None,
                retry: Instant::now(),
                failed: None,
                ahead: OPENING_AHEAD,
            }),
            changed: Condvar::new(),
            closed: AtomicBool::new(false),
        };
        // The start of the film, asked for as any other part, says whether the server answers
        // in parts and how long the whole is.
        let response = match shared.get(0, OPENING_AHEAD) {
            Ok(response) => response,
            Err(e) => {
                log::info!("{shown}: {e}; FFmpeg is to fetch it");
                return None;
            }
        };
        let size = header(&response, "Content-Range").and_then(|range| range.rsplit_once('/')).and_then(|(_, total)| total.trim().parse::<u64>().ok());
        let kind = header(&response, "Content-Type").unwrap_or("").to_ascii_lowercase();
        let (Some(size), 206) = (size, response.status().as_u16()) else {
            log::info!("{shown}: the server does not send it in parts; FFmpeg is to fetch it");
            return None;
        };
        if kind.contains("mpegurl") || kind.contains("dash+xml") || size == 0 {
            return None;
        }
        let mut first = Vec::new();
        let _ = response.into_body().into_reader().take(OPENING_AHEAD.min(size)).read_to_end(&mut first);
        let shared = Arc::new(Shared { size, ..shared });
        {
            let mut state = shared.state.lock().unwrap();
            for (index, data) in first.chunks(BLOCK as usize).enumerate() {
                if data.len() == shared.block_len(index as u64) {
                    state.blocks.insert(index as u64, (data.to_vec(), Instant::now()));
                }
            }
        }
        log::info!("{shown}: {:.1} MB, fetched ahead of reading", size as f64 / 1e6);
        Some(Remote { shared })
    }

    /// How fast the film goes, in its bytes a second: what decides how far ahead is fetched.
    pub fn set_rate(&self, bytes_a_second: f64) {
        if bytes_a_second.is_finite() && bytes_a_second > 0.0 {
            let ahead = ((bytes_a_second * SECONDS_AHEAD) as u64).clamp(LEAST_AHEAD, MOST_AHEAD);
            let mut state = self.shared.state.lock().unwrap();
            state.ahead = ahead;
            self.shared.plan(&mut state);
            drop(state);
            self.shared.changed.notify_all();
        }
    }

    pub fn size(&self) -> u64 {
        self.shared.size
    }

    /// Why the server stopped giving the film, if it has: asked again and again, and refused.
    pub fn failure(&self) -> Option<String> {
        self.shared.state.lock().unwrap().failed.clone()
    }

    /// Stop fetching, and let any read waiting give up.
    pub fn close(&self) {
        // Every request looks at `closed` as well as at its own cancel. The lock is held only
        // for moments (a block copied in, a plan made), never over the network.
        self.shared.closed.store(true, Ordering::Relaxed);
        let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        for run in state.runs.iter() {
            run.cancel.store(true, Ordering::Relaxed);
        }
        // Under the lock: a read between its look at `closed` and its wait would miss the word
        // given outside it, and wait for ever (it looked again every tenth of a second).
        self.shared.changed.notify_all();
        drop(state);
    }

    /// An FFmpeg reader over this film, for a format context's `pb`.
    pub fn io(&self) -> Io {
        let reader = Box::into_raw(Box::new(Reader { shared: self.shared.clone(), at: 0 }));
        unsafe {
            let size = 64 * 1024;
            let buffer = ffi::av_malloc(size) as *mut u8;
            let context = ffi::avio_alloc_context(buffer, size as c_int, 0, reader as *mut c_void, Some(read_packet), None, Some(seek));
            Io { context, reader }
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.close();
    }
}

struct Reader {
    shared: Arc<Shared>,
    at: u64,
}

/// FFmpeg's reader over a [`Remote`], freed when dropped -- after the format context using it
/// is closed.
pub struct Io {
    pub context: *mut ffi::AVIOContext,
    reader: *mut Reader,
}
unsafe impl Send for Io {}

impl Drop for Io {
    fn drop(&mut self) {
        unsafe {
            if !self.context.is_null() {
                ffi::av_freep(&mut (*self.context).buffer as *mut *mut u8 as *mut c_void);
                ffi::avio_context_free(&mut self.context);
            }
            drop(Box::from_raw(self.reader));
        }
    }
}

unsafe extern "C" fn read_packet(opaque: *mut c_void, buffer: *mut u8, size: c_int) -> c_int {
    let reader = &mut *(opaque as *mut Reader);
    let into = std::slice::from_raw_parts_mut(buffer, size.max(0) as usize);
    match reader.shared.read(reader.at, into) {
        Ok(0) => ffi::AVERROR_EOF,
        Ok(count) => {
            reader.at += count as u64;
            count as c_int
        }
        Err(why) => {
            if !reader.shared.closed.load(Ordering::Relaxed) {
                log::warn!("{}: {why}", reader.shared.ask.shown);
            }
            ffi::AVERROR(libc::EIO as u32)
        }
    }
}

unsafe extern "C" fn seek(opaque: *mut c_void, offset: i64, whence: c_int) -> i64 {
    let reader = &mut *(opaque as *mut Reader);
    let size = reader.shared.size as i64;
    let to = match whence & !(ffi::AVSEEK_FORCE as c_int) {
        w if w == ffi::AVSEEK_SIZE as c_int => return size,
        libc::SEEK_SET => offset,
        libc::SEEK_CUR => reader.at as i64 + offset,
        libc::SEEK_END => size + offset,
        _ => return -1,
    };
    if to < 0 {
        return -1;
    }
    reader.at = to as u64;
    to
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn what_only_ffmpeg_can_fetch_is_left_to_it() {
        assert!(playlist("https://h/live/index.m3u8?token=1"));
        assert!(playlist("http://h/a.mpd"));
        assert!(!playlist("https://h/stream/S/Films/a.mkv"));
        assert!(headers(&[("user_agent".into(), "x".into()), ("referer".into(), "http://p".into())]).is_some());
        assert!(headers(&[("reconnect".into(), "1".into())]).is_none());
        let said = headers(&[("headers".into(), "A: 1\r\nB: two\r\n".into())]).unwrap();
        assert_eq!(said, vec![("A".to_string(), "1".to_string()), ("B".to_string(), "two".to_string())]);
    }

    /// A film server on 127.0.0.1 that answers a `Range` with its part (206) when `parts`, and
    /// with the whole otherwise; its address, and the requests it saw.
    pub(crate) fn film_server(film: Arc<Vec<u8>>, parts: bool) -> (String, Arc<Mutex<Vec<String>>>) {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/stream/S/Films/a.mkv", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let (seen, film) = (kept.clone(), film.clone());
                std::thread::spawn(move || {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if stream.read(&mut byte).unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&head).to_string();
                    seen.lock().unwrap().push(head.clone());
                    let range = head.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        let (from, to) = name.eq_ignore_ascii_case("range").then_some(value.trim().strip_prefix("bytes=")?.split_once('-')?)?;
                        let from: usize = from.parse().ok()?;
                        let to: usize = to.parse::<usize>().map_or(film.len() - 1, |to| to.min(film.len() - 1));
                        Some((from, to))
                    });
                    let _ = match range.filter(|_| parts) {
                        Some((from, to)) => stream
                            .write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Type: video/x-matroska\r\nContent-Range: bytes {from}-{to}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", film.len(), to + 1 - from).as_bytes())
                            .and_then(|_| stream.write_all(&film[from..=to])),
                        None => stream
                            .write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: video/x-matroska\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", film.len()).as_bytes())
                            .and_then(|_| stream.write_all(&film)),
                    };
                });
            }
        });
        (address, seen)
    }

    fn read_all(remote: &Remote, at: u64, into: &mut [u8]) {
        let mut done = 0;
        while done < into.len() {
            let got = remote.shared.read(at + done as u64, &mut into[done..]).unwrap();
            assert!(got > 0, "the film ended at {}", at + done as u64);
            done += got;
        }
    }

    /// A film is fetched in parts: its start on opening, then from wherever reading jumps to,
    /// each asked for with a `Range` and answered 206 with the part that was asked for.
    #[test]
    fn a_film_is_fetched_in_parts_from_wherever_reading_goes() {
        let film: Arc<Vec<u8>> = Arc::new((0..30_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect());
        let (address, seen) = film_server(film.clone(), true);
        let options = [("user_agent".to_string(), "SpatiReel/1".to_string()), ("headers".to_string(), "User-Agent: SpatiReel/2\r\nX-Token: k".to_string())];
        let remote = Remote::open(&address, &options).expect("fetched in parts");
        assert_eq!(remote.size(), film.len() as u64);
        let first = seen.lock().unwrap()[0].clone();
        assert!(first.to_ascii_lowercase().contains(&format!("range: bytes=0-{}", OPENING_AHEAD - 1)), "{first}");
        // Each header once, the last word on it kept.
        let agents: Vec<&str> = first.lines().filter(|l| l.to_ascii_lowercase().starts_with("user-agent:")).collect();
        assert_eq!(agents.len(), 1, "{first}");
        assert!(agents[0].ends_with("SpatiReel/2"), "{first}");
        assert!(first.to_ascii_lowercase().contains("x-token: k"), "{first}");

        let mut start = vec![0u8; 300_000];
        read_all(&remote, 0, &mut start);
        assert!(start[..] == film[..300_000]);
        // A seek: from the middle on, past what the opening fetched.
        let middle = 17_000_123u64;
        let mut there = vec![0u8; 2_500_000];
        read_all(&remote, middle, &mut there);
        assert!(there[..] == film[middle as usize..middle as usize + 2_500_000], "the middle came back changed");
        let asked: Vec<u64> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|head| head.to_ascii_lowercase().split("range: bytes=").nth(1)?.split('-').next()?.parse().ok())
            .collect();
        assert!(asked.iter().any(|&from| from > OPENING_AHEAD && from <= middle), "asked from {asked:?}");
        // And the end, as a demuxer reads an index there.
        let mut end = vec![0u8; 1000];
        read_all(&remote, film.len() as u64 - 1000, &mut end);
        assert!(end[..] == film[film.len() - 1000..]);
        remote.close();
    }

    /// A slow line is waited for however long the film's part takes, so long as something
    /// comes every 30 seconds; a line silent for longer is given up on. Over a minute, so not
    /// run by default: `cargo test -p spatiand-media --lib slow -- --ignored`.
    #[test]
    #[ignore]
    fn a_slow_line_is_waited_for_and_a_silent_one_is_not() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/a.mkv", listener.local_addr().unwrap());
        const SIZE: usize = 4 * 1024 * 1024;
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { continue };
                std::thread::spawn(move || {
                    let mut head = [0u8; 4096];
                    let _ = stream.read(&mut head);
                    let _ = stream.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{SIZE}\r\nContent-Length: {OPENING_AHEAD}\r\n\r\n", OPENING_AHEAD - 1).as_bytes());
                    // The first a piece every 3 seconds, 45 seconds in all; the second half and
                    // then nothing for 40 seconds.
                    for piece in 0..16 {
                        if n == 1 && piece == 8 {
                            std::thread::sleep(Duration::from_secs(40));
                            return;
                        }
                        std::thread::sleep(Duration::from_secs(if n == 0 { 3 } else { 0 }));
                        if stream.write_all(&vec![1u8; OPENING_AHEAD as usize / 16]).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        let started = Instant::now();
        let remote = Remote::open(&address, &[]).expect("fetched in parts");
        assert_eq!(remote.shared.state.lock().unwrap().blocks.len() as u64, OPENING_AHEAD / BLOCK, "the slow start was not read whole");
        println!("slow: {:?}", started.elapsed());
        assert!(started.elapsed() > Duration::from_secs(40));
        let started = Instant::now();
        // Opened with what came before the silence: the rest is asked for again when read.
        let silent = Remote::open(&address, &[]).expect("opened");
        println!("silent: {:?}", started.elapsed());
        assert!(started.elapsed() >= Duration::from_secs(29) && started.elapsed() < Duration::from_secs(39));
        assert_eq!(silent.shared.state.lock().unwrap().blocks.len() as u64, OPENING_AHEAD / BLOCK / 2);
    }

    /// A server that answers a `Range` with the whole film is left to FFmpeg.
    #[test]
    fn a_server_that_sends_only_the_whole_is_left_to_ffmpeg() {
        let film: Arc<Vec<u8>> = Arc::new(vec![7u8; 3_000_000]);
        let (address, _) = film_server(film, false);
        assert!(Remote::open(&address, &[]).is_none());
    }
}
