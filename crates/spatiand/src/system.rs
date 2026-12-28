//! What the machine is doing, for the sidecar.
//!
//! All of it comes out of `/proc` and `/sys`, which means it works on any Linux rather than
//! only on a Deck, and needs no daemon, no D-Bus and no permissions beyond reading files.
//!
//! The parsing is separated from the reading so it can be tested against real captured text.
//! That matters more than it looks: `/proc/stat` is a cumulative counter, so a busy percentage
//! is a *difference* between two readings, and an off-by-one in which fields count as idle
//! produces a number that is plausible, stable, and wrong.

use std::collections::VecDeque;

/// How many samples of history the graphs keep.
///
/// At one sample a second this is a minute and a half, which is long enough to see a shader
/// compile or a page load as a shape rather than a spike.
pub const HISTORY: usize = 90;

/// A named measurement with a short history.
#[derive(Debug, Clone)]
pub struct Series {
    pub label: &'static str,
    samples: VecDeque<f32>,
}

impl Series {
    pub fn new(label: &'static str) -> Self {
        Self {
            label,
            samples: VecDeque::with_capacity(HISTORY),
        }
    }

    pub fn push(&mut self, value: f32) {
        if self.samples.len() == HISTORY {
            self.samples.pop_front();
        }
        self.samples.push_back(value.clamp(0.0, 1.0));
    }

    pub fn latest(&self) -> f32 {
        self.samples.back().copied().unwrap_or(0.0)
    }

    pub fn samples(&self) -> impl Iterator<Item = f32> + '_ {
        self.samples.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Kept beside `len` because clippy asks for the pair and a reader expects it, even
    /// though only `len` is called today.
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

/// Cumulative CPU jiffies, as `/proc/stat` reports them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuTotals {
    pub busy: u64,
    pub total: u64,
}

/// Parse the aggregate `cpu` line of `/proc/stat`.
///
/// Fields are user, nice, system, idle, iowait, irq, softirq, steal, guest, guest_nice. Idle
/// and iowait are the only ones that are *not* work — counting iowait as busy is the classic
/// mistake here and makes a machine waiting on disk look pegged.
pub fn parse_cpu(text: &str) -> Option<CpuTotals> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let values: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|v| v.parse().ok())
        .collect();
    if values.len() < 5 {
        return None;
    }
    let total: u64 = values.iter().sum();
    let idle = values[3] + values[4];
    Some(CpuTotals {
        busy: total.saturating_sub(idle),
        total,
    })
}

/// Fraction of memory in use, from `/proc/meminfo`.
///
/// `MemAvailable` rather than `MemFree`: free memory on Linux is nearly always small because
/// the kernel uses the rest for cache, and reporting it would show a healthy machine as
/// permanently full.
pub fn parse_memory(text: &str) -> Option<f32> {
    let field = |name: &str| -> Option<f64> {
        text.lines()
            .find(|l| l.starts_with(name))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    };
    let total = field("MemTotal:")?;
    let available = field("MemAvailable:")?;
    if total <= 0.0 {
        return None;
    }
    Some(((total - available) / total) as f32)
}

/// Two rates that belong together, in bytes a second, with a short history.
///
/// A pair rather than two [`Series`], because they share one graph and one scale: download and
/// upload drawn against different ceilings would make a trickle of one look as big as a flood
/// of the other. And bytes rather than a fraction, because a link or a disk has no natural
/// "100%" to divide by -- the graph scales to what the history has actually seen.
#[derive(Debug, Clone)]
pub struct Rates {
    pub label: &'static str,
    /// What each half is called in the reading, in the order they are pushed.
    pub names: [&'static str; 2],
    samples: VecDeque<[f32; 2]>,
}

/// The least a rate graph is scaled to, in bytes a second.
///
/// Without a floor an idle link scales its own background chatter to full height, and a panel
/// that shows a few hundred bytes of mDNS as a wall of bars says "busy" when nothing is.
pub const RATE_FLOOR: f32 = 256.0 * 1024.0;

impl Rates {
    pub fn new(label: &'static str, names: [&'static str; 2]) -> Self {
        Self {
            label,
            names,
            samples: VecDeque::with_capacity(HISTORY),
        }
    }

    pub fn push(&mut self, value: [f32; 2]) {
        if self.samples.len() == HISTORY {
            self.samples.pop_front();
        }
        let clean = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
        self.samples.push_back([clean(value[0]), clean(value[1])]);
    }

    pub fn latest(&self) -> [f32; 2] {
        self.samples.back().copied().unwrap_or([0.0, 0.0])
    }

    pub fn samples(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.samples.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// The top of the graph: the most either half has reached in the history shown.
    pub fn scale(&self) -> f32 {
        self.samples
            .iter()
            .flat_map(|pair| pair.iter().copied())
            .fold(RATE_FLOOR, f32::max)
    }
}

/// A rate as a person reads it: `740 KB/s`, `12 MB/s`, `1.4 MB/s`.
///
/// Binary units, as every file manager and `iftop` show them. Two significant figures below
/// ten and none above, so the reading does not flicker in its last digit once a second.
pub fn format_rate(bytes_per_second: f32) -> String {
    let b = bytes_per_second.max(0.0);
    const K: f32 = 1024.0;
    let scaled = |v: f32, unit: &str| {
        if v < 9.95 {
            format!("{v:.1} {unit}")
        } else {
            format!("{v:.0} {unit}")
        }
    };
    if b < K {
        format!("{b:.0} B/s")
    } else if b < K * K {
        format!("{:.0} KB/s", b / K)
    } else if b < K * K * K {
        scaled(b / (K * K), "MB/s")
    } else {
        scaled(b / (K * K * K), "GB/s")
    }
}

/// Bytes received and sent, summed over the interfaces `counts` accepts, from `/proc/net/dev`.
///
/// Which interfaces count is the caller's business. Summing all of them double-counts: a
/// packet sent over Tailscale appears once on `tailscale0` and again, wrapped, on `wlan0`,
/// and loopback carries nothing that ever left the machine.
pub fn parse_net(text: &str, counts: impl Fn(&str) -> bool) -> Option<[u64; 2]> {
    let mut total = [0u64; 2];
    let mut any = false;
    // The first two lines are column headings. Each interface is `name: rx... tx...`, where
    // a large counter can run straight into the colon, so split there rather than on space.
    for line in text.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if !counts(name) {
            continue;
        }
        let fields: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        // Receive bytes first, transmit bytes ninth: eight receive columns, then transmit.
        if fields.len() < 9 {
            continue;
        }
        total[0] += fields[0];
        total[1] += fields[8];
        any = true;
    }
    any.then_some(total)
}

/// Bytes read and written, summed over the disks `counts` accepts, from `/proc/diskstats`.
///
/// The kernel counts in 512-byte sectors here whatever the device's real sector size is.
/// Partitions have to be left out by the caller, or every byte is counted once for the disk
/// and again for the partition it landed on.
pub fn parse_disk(text: &str, counts: impl Fn(&str) -> bool) -> Option<[u64; 2]> {
    let mut total = [0u64; 2];
    let mut any = false;
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        // major minor name, reads merged sectors-read ms, writes merged sectors-written ...
        if fields.len() < 10 || !counts(fields[2]) {
            continue;
        }
        let (Ok(read), Ok(written)) = (fields[5].parse::<u64>(), fields[9].parse::<u64>()) else {
            continue;
        };
        total[0] += read * 512;
        total[1] += written * 512;
        any = true;
    }
    any.then_some(total)
}

/// Everything the sidecar shows, sampled on a timer.
pub struct Monitors {
    pub cpu: Series,
    pub gpu: Series,
    pub memory: Series,
    /// Received and sent, over the machine's real network hardware.
    pub network: Rates,
    /// Read and written, over its real disks.
    pub disk: Rates,
    previous_cpu: CpuTotals,
    previous_net: Option<[u64; 2]>,
    previous_disk: Option<[u64; 2]>,
    last_sample: std::time::Instant,
}

impl Default for Monitors {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitors {
    pub fn new() -> Self {
        Self {
            cpu: Series::new("CPU"),
            gpu: Series::new("GPU"),
            memory: Series::new("MEM"),
            network: Rates::new("NET", ["\u{2193}", "\u{2191}"]),
            disk: Rates::new("DISK", ["R", "W"]),
            previous_cpu: read_cpu().unwrap_or_default(),
            previous_net: read_net(),
            previous_disk: read_disk(),
            last_sample: std::time::Instant::now(),
        }
    }

    /// Take a reading if enough time has passed. Returns whether anything changed.
    pub fn tick(&mut self) -> bool {
        let elapsed = self.last_sample.elapsed();
        if elapsed < std::time::Duration::from_secs(1) {
            return false;
        }
        self.last_sample = std::time::Instant::now();

        // Per second of the interval actually measured, not per tick. The loop that calls this
        // can stall for a moment, and dividing a 1.4 s interval's bytes by one second would
        // show a spike that never happened.
        let seconds = elapsed.as_secs_f32();
        let rate = |now: Option<[u64; 2]>, before: &mut Option<[u64; 2]>| -> [f32; 2] {
            let rates = match (now, *before) {
                // Saturating, because a counter goes backwards when an interface is replaced
                // or a disk removed, and that is not a negative rate.
                (Some(n), Some(b)) => [0, 1].map(|i| n[i].saturating_sub(b[i]) as f32 / seconds),
                _ => [0.0, 0.0],
            };
            *before = now;
            rates
        };
        self.network.push(rate(read_net(), &mut self.previous_net));
        self.disk.push(rate(read_disk(), &mut self.previous_disk));

        if let Some(now) = read_cpu() {
            let busy = now.busy.saturating_sub(self.previous_cpu.busy) as f32;
            let total = now.total.saturating_sub(self.previous_cpu.total) as f32;
            // A zero interval happens if the clock jumps; reporting 0% is better than NaN,
            // which propagates into the graph and draws nothing at all.
            self.cpu.push(if total > 0.0 { busy / total } else { 0.0 });
            self.previous_cpu = now;
        }
        self.gpu.push(read_gpu_busy().unwrap_or(0.0));
        self.memory.push(read_memory().unwrap_or(0.0));
        true
    }
}

#[cfg(not(target_os = "android"))]
fn read_cpu() -> Option<CpuTotals> {
    parse_cpu(&std::fs::read_to_string("/proc/stat").ok()?)
}

/// On Android an app may not read the machine's CPU time, only its own: this is Spatiand's
/// share of every core, which on the Beam Pro is most of what the phone is doing.
#[cfg(target_os = "android")]
fn read_cpu() -> Option<CpuTotals> {
    let text = std::fs::read_to_string("/proc/self/stat").ok()?;
    // After the command name, which is in brackets and may hold spaces.
    let fields: Vec<&str> = text.rsplit_once(')')?.1.split_whitespace().collect();
    let busy = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    let cores = std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(1);
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    // Clock ticks are hundredths of a second on Android.
    let ticks = now.tv_sec as u64 * 100 + now.tv_nsec as u64 / 10_000_000;
    Some(CpuTotals { busy, total: ticks * cores })
}

fn read_memory() -> Option<f32> {
    parse_memory(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

/// Nothing on Android: the Beam Pro shows no monitors (its touch area is the pad and nothing
/// else, `android/panel.rs`, at the owner's word on 2026-09-27), so nothing makes a [`Monitors`]
/// there, and an app may not read `/proc/net/dev`. Were they shown again, the bytes would come
/// from the app's Java side (`TrafficStats`), as they did while the phone drew them.
#[cfg(target_os = "android")]
fn read_net() -> Option<[u64; 2]> {
    None
}

/// Only interfaces backed by hardware, which is what `device` under sysfs means. That leaves
/// out loopback, Tailscale, bridges and VPNs, all of which carry traffic that is also counted
/// on the real interface underneath.
#[cfg(not(target_os = "android"))]
fn read_net() -> Option<[u64; 2]> {
    parse_net(&std::fs::read_to_string("/proc/net/dev").ok()?, |name| {
        std::path::Path::new("/sys/class/net")
            .join(name)
            .join("device")
            .exists()
    })
}

/// Only whole physical disks: those under `/sys/block` with a device behind them. Partitions
/// are not listed there, and loop, zram and device-mapper nodes have no `device`.
fn read_disk() -> Option<[u64; 2]> {
    parse_disk(&std::fs::read_to_string("/proc/diskstats").ok()?, |name| {
        std::path::Path::new("/sys/block")
            .join(name)
            .join("device")
            .exists()
    })
}

/// GPU utilisation from Adreno's driver: busy and total cycles over its last window.
#[cfg(target_os = "android")]
fn read_gpu_busy() -> Option<f32> {
    let text = std::fs::read_to_string("/sys/class/kgsl/kgsl-3d0/gpubusy").ok()?;
    let mut numbers = text.split_whitespace().filter_map(|n| n.parse::<f64>().ok());
    let (busy, total) = (numbers.next()?, numbers.next()?);
    (total > 0.0).then(|| (busy / total).clamp(0.0, 1.0) as f32)
}

/// GPU utilisation, if the driver publishes it. amdgpu does; many do not.
#[cfg(not(target_os = "android"))]
fn read_gpu_busy() -> Option<f32> {
    let entries = std::fs::read_dir("/sys/class/drm").ok()?;
    for entry in entries.flatten() {
        let path = entry.path().join("device/gpu_busy_percent");
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(percent) = text.trim().parse::<f32>() {
                return Some((percent / 100.0).clamp(0.0, 1.0));
            }
        }
    }
    None
}

/// Screen brightness as a fraction, and the file to write to change it.
pub struct Backlight {
    pub path: std::path::PathBuf,
    pub max: u32,
}

impl Backlight {
    pub fn find() -> Option<Self> {
        let entries = std::fs::read_dir("/sys/class/backlight").ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            let max = std::fs::read_to_string(path.join("max_brightness"))
                .ok()?
                .trim()
                .parse()
                .ok()?;
            return Some(Self {
                path: path.join("brightness"),
                max,
            });
        }
        None
    }

    pub fn level(&self) -> Option<f32> {
        let value: u32 = std::fs::read_to_string(&self.path)
            .ok()?
            .trim()
            .parse()
            .ok()?;
        Some(value as f32 / self.max.max(1) as f32)
    }

    /// Writing here needs the file to be writable by the session, which it is on SteamOS via
    /// a udev rule (`tools/install-udev-rules.sh`). Failure is reported rather than swallowed so the caller can say so.
    ///
    /// When it is not -- SteamOS' udev rule for it does not survive an update, and the file is
    /// then the system's alone -- the session asks logind to, which allows it to the active
    /// session on a seat. See [`via_logind`].
    pub fn set(&self, level: f32) -> std::io::Result<()> {
        let value = (level.clamp(0.0, 1.0) * self.max as f32).round() as u32;
        match std::fs::write(&self.path, value.to_string()) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                let name = self.path.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned());
                match name {
                    Some(name) => {
                        via_logind(name, value);
                        Ok(())
                    }
                    None => Err(e),
                }
            }
            other => other,
        }
    }
}

/// Ask logind to set a backlight: `Session.SetBrightness("backlight", name, value)`.
///
/// Through `busctl`, on a thread of its own that only ever sends the newest value: a slider
/// sends one per touch sample, and a process per sample would be a queue of them still
/// running a second after the finger is up.
fn via_logind(name: String, value: u32) {
    use std::sync::{Condvar, Mutex, Once};
    static SLOT: Mutex<Option<(String, u32)>> = Mutex::new(None);
    static WAKE: Condvar = Condvar::new();
    static START: Once = Once::new();
    START.call_once(|| {
        std::thread::Builder::new()
            .name("backlight".into())
            .spawn(|| loop {
                let (name, value) = {
                    let mut pending = SLOT.lock().unwrap();
                    while pending.is_none() {
                        pending = WAKE.wait(pending).unwrap();
                    }
                    pending.take().unwrap()
                };
                let result = std::process::Command::new("busctl")
                    .args([
                        "call",
                        "org.freedesktop.login1",
                        "/org/freedesktop/login1/session/auto",
                        "org.freedesktop.login1.Session",
                        "SetBrightness",
                        "ssu",
                        "backlight",
                        &name,
                        &value.to_string(),
                    ])
                    .output();
                match result {
                    Ok(out) if !out.status.success() => {
                        log::warn!("logind would not set the backlight: {}", String::from_utf8_lossy(&out.stderr).trim())
                    }
                    Err(e) => log::warn!("could not run busctl to set the backlight: {e}"),
                    _ => {}
                }
            })
            .expect("a thread for the backlight");
    });
    *SLOT.lock().unwrap() = Some((name, value));
    WAKE.notify_one();
}

/// The outputs and inputs and how loud they are: PipeWire's, over the engine's own connection
/// (`spatiand_audio::devices`), which hears of each change and is asked nothing. None on the
/// phone and the Mac, whose own app has the lists; the volume is the Mac's own (`mac::volume`),
/// and on the phone the app's to turn.
#[cfg(target_os = "linux")]
fn sound() -> Option<&'static spatiand_audio::devices::Devices> {
    spatiand_audio::devices::devices()
}

/// The output volume.
pub fn volume() -> Option<f32> {
    volume_state().map(|(level, _)| level)
}

/// The output volume and whether it is muted: what the room shows when either changes
/// (`crate::volume_shown`).
pub fn volume_state() -> Option<(f32, bool)> {
    #[cfg(target_os = "linux")]
    return sound()?.now().volume.map(|(level, muted)| (level.clamp(0.0, 1.5), muted));
    #[cfg(target_os = "macos")]
    return crate::mac::volume::state();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    None
}

/// Set the output volume, as a fraction.
///
/// Capped at 1.0 rather than passing the slider's value straight through: PipeWire will happily
/// go above unity, and a slider whose right-hand end is 150% has most of its travel in the
/// range where the Deck's speakers distort.
pub fn set_volume(level: f32) {
    let level = level.clamp(0.0, 1.0);
    #[cfg(target_os = "linux")]
    if let Some(sound) = sound() {
        sound.set_volume(level);
    }
    #[cfg(target_os = "macos")]
    crate::mac::volume::set_level(level);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = level;
}

/// Mute or unmute the output.
pub fn set_muted(muted: bool) {
    #[cfg(target_os = "linux")]
    if let Some(sound) = sound() {
        sound.set_muted(muted);
    }
    #[cfg(target_os = "macos")]
    crate::mac::volume::set_muted(muted);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = muted;
}

/// Flip the output's mute, whichever way it is.
pub fn toggle_mute() {
    if let Some((_, muted)) = volume_state() {
        set_muted(!muted);
    }
}

/// Have this called, from a thread of the watch's own, when the volume, the lists or which of them
/// is the default has changed.
pub fn on_sound_changed(told: impl Fn() + Send + 'static) {
    #[cfg(target_os = "linux")]
    if let Some(sound) = sound() {
        sound.on_change(told);
    }
    #[cfg(not(target_os = "linux"))]
    drop(told);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_busy_excludes_idle_and_iowait() {
        // Counting iowait as work is the classic error and makes a machine waiting on disk
        // look pegged at 100%.
        let text = "cpu  100 20 30 1000 50 5 5 0 0 0\ncpu0 1 2 3 4 5\n";
        let t = parse_cpu(text).expect("parses");
        assert_eq!(t.total, 100 + 20 + 30 + 1000 + 50 + 5 + 5);
        assert_eq!(t.busy, t.total - 1050, "idle and iowait are not work");
    }

    #[test]
    fn a_truncated_cpu_line_is_rejected_rather_than_half_read() {
        assert!(parse_cpu("cpu  1 2\n").is_none());
        assert!(parse_cpu("something else\n").is_none());
    }

    #[test]
    fn memory_uses_available_not_free() {
        // Free memory on Linux is nearly always small because the kernel caches with the rest;
        // reporting it shows a healthy machine as permanently full.
        let text = "MemTotal:       15160360 kB\nMemFree:          200000 kB\n\
                    MemAvailable:   12625676 kB\n";
        let used = parse_memory(text).expect("parses");
        assert!((used - 0.167).abs() < 0.01, "got {used}");
    }

    #[test]
    fn memory_survives_a_missing_field() {
        assert!(parse_memory("MemTotal: 100 kB\n").is_none());
        assert!(parse_memory("").is_none());
    }

    /// `/proc/net/dev` as a Deck on Wi-Fi with Tailscale up prints it, including a receive
    /// counter large enough to run into its colon.
    const NET_DEV: &str = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo:  901234     100    0    0    0     0          0         0   901234     100    0    0    0     0       0          0
 wlan0:12345678901 9000    0    0    0     0          0         0  5550000    4000    0    0    0     0       0          0
tailscale0: 3000000   2000    0    0    0     0          0         0  1000000    1000    0    0    0     0       0          0
";

    #[test]
    fn network_traffic_is_counted_once_on_the_real_interface() {
        let only_wlan = parse_net(NET_DEV, |name| name == "wlan0");
        assert_eq!(only_wlan, Some([12_345_678_901, 5_550_000]));
    }

    #[test]
    fn no_real_interface_is_no_reading_rather_than_zero() {
        assert_eq!(parse_net(NET_DEV, |_| false), None);
    }

    const DISKSTATS: &str = "\
 259       0 nvme0n1 5000 10 400000 900 3000 20 200000 800 0 1000 1700 0 0 0 0 0 0
 259       1 nvme0n1p1 100 0 8000 10 50 0 4000 5 0 20 15 0 0 0 0 0 0
   7       0 loop0 20 0 160 1 0 0 0 0 0 1 1 0 0 0 0 0 0
";

    #[test]
    fn a_disk_is_counted_in_bytes_and_its_partitions_are_not_counted_again() {
        let whole = parse_disk(DISKSTATS, |name| name == "nvme0n1");
        assert_eq!(whole, Some([400_000 * 512, 200_000 * 512]));
    }

    #[test]
    fn a_rate_reads_the_way_a_person_says_it() {
        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(format_rate(740.0 * 1024.0), "740 KB/s");
        assert_eq!(format_rate(1.44 * 1024.0 * 1024.0), "1.4 MB/s");
        assert_eq!(format_rate(12.3 * 1024.0 * 1024.0), "12 MB/s");
    }

    #[test]
    fn an_idle_link_is_not_drawn_as_a_busy_one() {
        let mut rates = Rates::new("NET", ["d", "u"]);
        rates.push([300.0, 40.0]);
        assert_eq!(rates.scale(), RATE_FLOOR, "background chatter must not fill the graph");
        rates.push([4.0e6, 1.0e5]);
        assert_eq!(rates.scale(), 4.0e6);
        rates.push([f32::NAN, -5.0]);
        assert_eq!(rates.latest(), [0.0, 0.0]);
    }

    #[test]
    fn a_series_keeps_a_bounded_history() {
        // Unbounded, this grows for the life of the session and the graph's horizontal scale
        // changes every second.
        let mut s = Series::new("x");
        for i in 0..(HISTORY * 3) {
            s.push(i as f32 / (HISTORY * 3) as f32);
        }
        assert_eq!(s.len(), HISTORY);
        assert!(
            s.latest() > 0.9,
            "the newest sample should be the last pushed"
        );
    }

    #[test]
    fn a_series_clamps_out_of_range_readings() {
        // A driver reporting 101% or a negative delta would otherwise draw outside the graph.
        let mut s = Series::new("x");
        s.push(4.0);
        assert_eq!(s.latest(), 1.0);
        s.push(-2.0);
        assert_eq!(s.latest(), 0.0);
    }

    #[test]
    fn an_empty_series_reads_as_zero_rather_than_panicking() {
        assert_eq!(Series::new("x").latest(), 0.0);
        assert!(Series::new("x").is_empty());
    }
}

// --- audio devices ---

/// Which end of the audio path a device sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Output,
    Input,
}

impl Direction {
    pub const ALL: [Direction; 2] = [Direction::Output, Direction::Input];

    pub fn label(self) -> &'static str {
        match self {
            Direction::Output => "Output",
            Direction::Input => "Input",
        }
    }}

/// Somewhere sound can come from or go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    /// PipeWire's node id. Not stable across a replug.
    pub id: u32,
    /// Shortened for a panel read at arm's length. See [`friendly_name`].
    pub name: String,
    pub is_default: bool,
}

/// Everything currently available, in both directions, as it was last told of.
///
/// The room's own sinks, one for each window that makes a sound, and the ends of filters are left
/// out, and where the default input is a copy of a microphone that microphone is marked:
/// `spatiand_audio::devices`.
pub fn audio_devices() -> crate::sidecar::Audio {
    #[cfg(target_os = "linux")]
    if let Some(sound) = sound() {
        let now = sound.now();
        return crate::sidecar::Audio { outputs: shown(now.outputs), inputs: shown(now.inputs) };
    }
    crate::sidecar::Audio::default()
}

#[cfg(target_os = "linux")]
fn shown(devices: Vec<spatiand_audio::devices::Device>) -> Vec<AudioDevice> {
    devices.into_iter().map(|device| AudioDevice { id: device.id, name: friendly_name(&device.name), is_default: device.is_default }).collect()
}

/// Whether sound devices can be listed and chosen here: what the room's *Sound devices* row needs
/// to be worth offering.
pub fn can_choose_audio() -> bool {
    #[cfg(target_os = "linux")]
    return spatiand_audio::devices::usable();
    #[cfg(not(target_os = "linux"))]
    false
}

/// Make a device the default. The session manager moves what already plays there over to it, as
/// for the desktop's own picker.
pub fn set_default_device(id: u32) {
    #[cfg(target_os = "linux")]
    if let Some(sound) = sound() {
        sound.choose(id);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = id;
}

/// Turn a driver's name for a device into one a person would use.
///
/// PipeWire reports what the kernel calls the hardware, which on this machine means
/// "ACP/ACP3X/ACP6x Audio Coprocessor Speaker" — accurate, and useless on a panel four inches
/// wide. The buddy asked for the glasses, the Deck and a headset to be recognisable, and
/// these are the substitutions that make them so.
///
/// Substring rules rather than a lookup by id, because ids are not stable across a replug.
/// Anything unmatched passes through with its whitespace tidied, so an unknown USB interface
/// still appears — under an ugly name, which is better than not appearing.
pub fn friendly_name(raw: &str) -> String {
    // Longest first: "Internal Microphone" has to be replaced before "Microphone" would be.
    const RULES: [(&str, &str); 8] = [
        ("ACP/ACP3X/ACP6x Audio Coprocessor", "Deck"),
        ("Internal Microphone", "Microphone"),
        ("Analog Stereo", ""),
        ("Digital Stereo", ""),
        // The glasses present as an ALSA card called "Air". Matched on the word so it cannot
        // eat the "air" inside another device's name.
        ("Air Mono", "Glasses Microphone"),
        ("Air", "Glasses"),
        ("Headphones", "Headphones"),
        ("Mono", ""),
    ];
    let mut name = raw.to_string();
    for (from, to) in RULES {
        if from == "Air" {
            // The whole word only: "AirPods Pro" is somebody's headset, not the glasses.
            if name.split_whitespace().any(|word| word == from) {
                name = name
                    .split_whitespace()
                    .map(|word| if word == from { to } else { word })
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        } else if name.contains(from) {
            name = name.replace(from, to);
        }
    }
    // Collapse whatever runs of whitespace the substitutions left behind.
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        raw.trim().to_string()
    } else {
        name
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn the_decks_devices_are_named_so_that_they_are_known_at_a_glance() {
        // The owner's requirement, quite literally: the glasses, the Deck and a headset have to be
        // recognisable. As the Deck names them, with the glasses plugged in; and one that nobody
        // wrote a rule for, which is still offered.
        let devices = [
            "ACP/ACP3X/ACP6x Audio Coprocessor Headphones",
            "ACP/ACP3X/ACP6x Audio Coprocessor Speaker",
            "Air Analog Stereo",
            "Air Mono",
            "ACP/ACP3X/ACP6x Audio Coprocessor Internal Microphone",
            "Jabra Evolve2 65",
        ];
        let devices = devices.map(|name| spatiand_audio::devices::Device { id: 81, name: name.into(), is_default: name.starts_with("Air") });
        let shown = shown(devices.into());
        let names: Vec<&str> = shown.iter().map(|device| device.name.as_str()).collect();
        assert_eq!(names, ["Deck Headphones", "Deck Speaker", "Glasses", "Glasses Microphone", "Deck Microphone", "Jabra Evolve2 65"]);
        assert!(shown[2].is_default && !shown[0].is_default);
    }

    #[test]
    fn a_name_that_is_only_noise_keeps_its_original() {
        // "Air Mono" maps to a real name, but a device called just "Mono" would be erased
        // entirely by the tidying rules. Better an odd name than a blank row.
        assert_eq!(friendly_name("Mono"), "Mono");
        assert_eq!(friendly_name("Analog Stereo"), "Analog Stereo");
    }

    #[test]
    fn tidying_does_not_leave_double_spaces_behind() {
        // Removing a word from the middle of a name leaves two spaces where one belongs, and
        // the gap is obvious in a proportional font.
        let name = friendly_name("Air Analog Stereo");
        assert!(!name.contains("  "), "{name:?}");
        assert_eq!(name, "Glasses");
    }
}

/// What the platform's app says this device is called, where its host name names nothing: on
/// Android, the phone's own name (Settings' "Device name", or its model), handed over before the
/// session starts (`Native.deviceName`). Empty where the host name says it.
pub static DEVICE_NAME: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// What this machine is called, for the launcher's list of machines, pairing with hosts and
/// SpatiKey: its host name, without a domain -- or, where that names nothing (Android answers
/// "localhost"), what the platform says it is called.
pub fn machine_name() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: a buffer of the length said, which the call fills with a C string.
    let ok = unsafe { libc::gethostname(buffer.as_mut_ptr() as *mut libc::c_char, buffer.len() - 1) } == 0;
    let name = ok
        .then(|| std::ffi::CStr::from_bytes_until_nul(&buffer).ok())
        .flatten()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let given = DEVICE_NAME.lock().map(|n| n.clone()).unwrap_or_default();
    chosen_name(&name, &given)
}

/// The host name without its domain, unless it names nothing; then the name the platform gave;
/// then "This device".
fn chosen_name(host: &str, given: &str) -> String {
    let host = host.split('.').next().unwrap_or("").trim();
    let given = given.trim();
    if !host.is_empty() && host != "localhost" {
        host.to_string()
    } else if !given.is_empty() {
        given.to_string()
    } else {
        "This device".into()
    }
}

#[cfg(test)]
mod name_tests {
    use super::chosen_name;

    #[test]
    fn a_machine_is_named_by_its_host_name_without_a_domain() {
        assert_eq!(chosen_name("steamdeck.local", ""), "steamdeck");
        assert_eq!(chosen_name("deepmagpie", "Anything"), "deepmagpie");
    }

    #[test]
    fn a_phone_whose_host_name_names_nothing_is_called_what_it_says() {
        assert_eq!(chosen_name("localhost", "Beam Pro"), "Beam Pro");
        assert_eq!(chosen_name("", " Paulus's Beam Pro "), "Paulus's Beam Pro");
        assert_eq!(chosen_name("localhost", ""), "This device");
    }
}
