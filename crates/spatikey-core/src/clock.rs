//! The clock that what may not be left open is timed by: one that goes on while the computer
//! sleeps. Rust's `Instant` stands still then, on Linux and Android (CLOCK_MONOTONIC) and on the
//! Mac (the time awake) alike, and a SpatiKey opened in the evening was open still in the morning.

use std::ops::Add;
use std::time::Duration;

/// A moment of that clock, since the computer was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(Duration);

/// Linux's and Android's.
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
/// The Mac's continuous clock (`mach_continuous_time`; asleep, CLOCK_UPTIME_RAW is what stands still).
#[cfg(any(target_os = "macos", target_os = "ios"))]
const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC_RAW;

impl Moment {
    pub fn now() -> Moment {
        let mut at = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: `at` is there to be written. The clock is one every system SpatiKey runs on has:
        // there is nothing else to fail.
        let read = unsafe { libc::clock_gettime(CLOCK, &mut at) };
        assert_eq!(read, 0, "the system has no clock that runs while it sleeps");
        Moment(Duration::new(at.tv_sec as u64, at.tv_nsec as u32))
    }

    /// How long after `earlier` this is; nothing, if it is before.
    pub fn since(self, earlier: Moment) -> Duration {
        self.0.saturating_sub(earlier.0)
    }

    /// How long ago this was.
    pub fn elapsed(self) -> Duration {
        Moment::now().since(self)
    }
}

impl Add<Duration> for Moment {
    type Output = Moment;

    fn add(self, more: Duration) -> Moment {
        Moment(self.0.saturating_add(more))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_measured_from_an_earlier_one() {
        let now = Moment::now();
        let night = Duration::from_secs(8 * 3600);
        assert_eq!((now + night).since(now), night);
        assert_eq!(now.since(now + night), Duration::ZERO);
        assert!(now + night > now && now.elapsed() < night);
    }

    /// The system's own count of the time since it was started, asleep or awake.
    #[cfg(target_os = "linux")]
    #[test]
    fn it_is_the_clock_that_counts_sleep() {
        let uptime = std::fs::read_to_string("/proc/uptime").unwrap();
        let uptime: f64 = uptime.split(' ').next().unwrap().parse().unwrap();
        assert!((Moment::now().0.as_secs_f64() - uptime).abs() < 5.0);
    }
}
