//! The buddy's own clock: the time as they say it and read it, where they are.
//!
//! **Where the buddy is, not where the host is** (2026-12-23): the mind runs on a host, and its
//! clock was the host's zone -- a device in another zone was told the wrong hour, and "remind me
//! at 7" went off at the host's 7. A device says its offset from UTC, in minutes, as it says hello,
//! with each request and when the buddy is at it (`link::Up::Hello`, `link::Ask`, `link::Up::Here`;
//! it changes with travel and with summer time); the session keeps the one the device the buddy is
//! at said last ([`Clock`], `crate::service`), and everything the mind says or reads of a clock
//! goes by it: the hour it is told, the time a reminder is set for and said as, the days of the
//! week, and a reminder by the day, whose hour is that hour where the buddy is when it falls due
//! (`crate::store::due_where`), as a phone's alarm is. With none said -- no device yet, or only
//! older ones -- the host's own zone.
//!
//! **An offset is not a zone**: it says nothing of summer time to come. So an offset the same as
//! the host's own, when it is said, is taken for the host's zone, summer time and all (a device at
//! home, as most are); another is the offset alone, until the device says another. A reminder set
//! for a day beyond a change of summer time where the buddy is, with no device saying the new offset
//! before it falls due, comes an hour early or late there; once one says it, a reminder by the day
//! follows, a reminder for once stays the moment it was set for.
//!
//! The host's own zone is the C library's: `localtime_r` turns a moment into the wall clock, and
//! `mktime` the wall clock back into a moment; an offset is arithmetic. No zone database: none is
//! needed for an offset, and the three systems' C libraries each have their own for the host's.

use std::sync::{Arc, Mutex};

/// Which clock a moment is read by: this machine's own zone (the C library's, its summer time with
/// it), or an offset from UTC, in minutes, as a device said it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Zone {
    #[default]
    Local,
    Offset(i32),
}

impl Zone {
    /// The zone a device's offset `minutes` is taken for, said at `now`: this machine's own when it
    /// is this machine's offset then (its summer time known), else the offset alone. None said: this
    /// machine's own.
    pub fn of(minutes: Option<i32>, now: u64) -> Zone {
        match minutes {
            Some(m) if m != offset_at(now, Zone::Local) => Zone::Offset(m),
            _ => Zone::Local,
        }
    }
}

/// **The buddy's clock**, as the session keeps it: shared by the session, which sets it from what the
/// device the buddy is at says, and by what the mind runs with -- its tools and its note of the
/// room (`crate::tools::Room`). This machine's own zone until it is set.
#[derive(Clone, Debug, Default)]
pub struct Clock(Arc<Mutex<Zone>>);

impl Clock {
    pub fn zone(&self) -> Zone {
        *self.0.lock().unwrap()
    }

    /// Set to `zone`: whether that changed it.
    pub fn set(&self, zone: Zone) -> bool {
        let mut held = self.0.lock().unwrap();
        if *held == zone {
            return false;
        }
        log::info!("pal: the buddy's clock is {}", match zone {
            Zone::Local => "this host's own zone".to_string(),
            Zone::Offset(m) => format!("UTC{}", hours_and_minutes(m)),
        });
        *held = zone;
        true
    }
}

/// This machine's offset from UTC now, in minutes: what a device says of itself. (The C library's
/// zone: on Linux and the Mac TZ or the system's, on Android the system's own, from its property.)
pub fn offset_here() -> i32 {
    offset_at(crate::store::now(), Zone::Local)
}

/// A moment's wall clock and calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Wall {
    year: i64,
    /// 1 to 12.
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    /// 0 Sunday to 6 Saturday.
    weekday: u32,
}

/// (`tzset` first: glibc's `localtime_r` reads the zone once, and a machine taken to another country,
/// its zone set there, went on with the old one until the program was started again, 2026-12-27.
/// With nothing changed it looks at one file's time.)
fn local(epoch: u64) -> libc::tm {
    let t = epoch as libc::time_t;
    extern "C" {
        // (Of every C library here; this version of the libc crate does not have it.)
        fn tzset();
    }
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        tzset();
        libc::localtime_r(&t, &mut tm)
    };
    tm
}

/// Days since 1970-01-01 of a date of the proleptic Gregorian calendar (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day since 1970-01-01 (`civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

fn wall(epoch: u64, zone: Zone) -> Wall {
    match zone {
        Zone::Local => {
            let tm = local(epoch);
            Wall { year: tm.tm_year as i64 + 1900, month: (tm.tm_mon + 1) as u32, day: tm.tm_mday as u32, hour: tm.tm_hour as u32, minute: tm.tm_min as u32, weekday: tm.tm_wday.clamp(0, 6) as u32 }
        }
        Zone::Offset(minutes) => {
            let seconds = epoch as i64 + minutes as i64 * 60;
            let days = seconds.div_euclid(86_400);
            let of_day = seconds.rem_euclid(86_400);
            let (year, month, day) = civil_from_days(days);
            Wall { year, month, day, hour: (of_day / 3600) as u32, minute: (of_day % 3600 / 60) as u32, weekday: (days + 4).rem_euclid(7) as u32 }
        }
    }
}

/// The offset from UTC, in minutes, of `zone` at `epoch`.
pub fn offset_at(epoch: u64, zone: Zone) -> i32 {
    match zone {
        Zone::Local => (local(epoch).tm_gmtoff / 60) as i32,
        Zone::Offset(minutes) => minutes,
    }
}

/// The moment a wall clock of `zone` says; `None` for one before 1970.
fn moment(year: i32, month: u32, day: u32, hour: u32, minute: u32, zone: Zone) -> Option<u64> {
    match zone {
        Zone::Local => {
            let mut tm: libc::tm = unsafe { std::mem::zeroed() };
            tm.tm_year = year - 1900;
            tm.tm_mon = month as i32 - 1;
            tm.tm_mday = day as i32;
            tm.tm_hour = hour as i32;
            tm.tm_min = minute as i32;
            tm.tm_isdst = -1;
            let t = unsafe { libc::mktime(&mut tm) };
            (t >= 0).then_some(t as u64)
        }
        Zone::Offset(minutes) => {
            let t = days_from_civil(year as i64, month, day) * 86_400 + hour as i64 * 3600 + minute as i64 * 60 - minutes as i64 * 60;
            (t >= 0).then_some(t as u64)
        }
    }
}

/// The day of the week at `epoch` by the buddy's clock: 0 Sunday to 6 Saturday.
pub fn weekday(epoch: u64, zone: Zone) -> u32 {
    wall(epoch, zone).weekday
}

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// "+09:00", "-03:30": an offset in minutes as it is written after "UTC".
fn hours_and_minutes(minutes: i32) -> String {
    format!("{}{:02}:{:02}", if minutes < 0 { '-' } else { '+' }, minutes.abs() / 60, minutes.abs() % 60)
}

/// Now, as the buddy's clock and calendar say it: for the model, which knows no time of its own.
pub fn now_line(epoch: u64, zone: Zone) -> String {
    let w = wall(epoch, zone);
    format!("{} {:04}-{:02}-{:02} {:02}:{:02} (UTC{})", DAYS[w.weekday as usize], w.year, w.month, w.day, w.hour, w.minute, hours_and_minutes(offset_at(epoch, zone)))
}

/// A moment as it would be said: "today at 20:00", "tomorrow at 08:30", "Friday 31-10 at 09:00".
pub fn spoken(epoch: u64, zone: Zone) -> String {
    let now = crate::store::now();
    let (today, then) = (wall(now, zone), wall(epoch, zone));
    let clock = format!("{:02}:{:02}", then.hour, then.minute);
    let day = |w: &Wall| (w.year, w.month, w.day);
    if day(&then) == day(&today) {
        format!("today at {clock}")
    } else if day(&then) == day(&wall(now + 86_400, zone)) {
        format!("tomorrow at {clock}")
    } else {
        format!("{} {:02}-{:02} at {clock}", DAYS[then.weekday as usize], then.day, then.month)
    }
}

/// A time the model wrote, as a moment by the buddy's clock: `20:00` (today, or tomorrow when that
/// has passed), `2026-10-29 08:30`, `2026-10-29T08:30(:00)`, `8:30pm`, `08:30 PM`. `None` for
/// anything it cannot read all of -- a part that is not a number is not taken as 0 -- for a day or
/// month that does not exist, and for a date and time already past.
pub fn parse_local(at: &str, now: u64, zone: Zone) -> Option<u64> {
    let at = at.trim().replace('T', " ").to_lowercase();
    // Twelve hours or twenty-four: "8:30pm", "8 p.m.", "08:30 PM".
    let (at, half) = match ["a.m.", "p.m.", "am", "pm"].iter().find(|s| at.ends_with(*s)) {
        Some(s) => (at[..at.len() - s.len()].trim().to_string(), Some(s.starts_with('p'))),
        None => (at, None),
    };
    let at = at.replace('.', ":");
    let (date, clock) = match at.split_once(' ') {
        Some((d, c)) => (Some(d.to_string()), c.trim().to_string()),
        None => (None, at.clone()),
    };
    let parts: Vec<u32> = clock.split(':').map(|p| p.trim().parse::<u32>().ok()).collect::<Option<_>>()?;
    let (mut hour, minute) = match parts.as_slice() {
        [h] => (*h, 0),
        [h, m] => (*h, *m),
        [h, m, s] if *s <= 59 => (*h, *m),
        _ => return None,
    };
    if let Some(pm) = half {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + if pm { 12 } else { 0 };
    }
    if hour > 23 || minute > 59 {
        return None;
    }
    match date {
        Some(d) => {
            let ymd: Vec<u32> = d.split('-').map(|p| p.parse::<u32>().ok()).collect::<Option<_>>()?;
            let [y, m, day] = ymd.as_slice() else { return None };
            let (y, m, day) = (*y, *m, *day);
            let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
            let days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
            if !(1..=12).contains(&m) || day == 0 || day > days[m as usize - 1] {
                return None;
            }
            moment(y as i32, m, day, hour, minute, zone).filter(|t| *t > now)
        }
        None => {
            let today = wall(now, zone);
            let t = moment(today.year as i32, today.month, today.day, hour, minute, zone)?;
            if t > now {
                return Some(t);
            }
            // Tomorrow, by tomorrow's clock: 24 hours on is an hour off where summer time begins or
            // ends in between. (The day after a month's last is the next month's first, to both of
            // `moment`'s ways.)
            moment(today.year as i32, today.month, today.day + 1, hour, minute, zone)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> Option<u64> {
        moment(year, month, day, hour, minute, Zone::Local)
    }

    #[test]
    fn a_time_of_day_is_today_or_tomorrow() {
        let now = here(2026, 10, 28, 21, 40).unwrap();
        let at = |s: &str| parse_local(s, now, Zone::Local);
        assert_eq!(at("22:15"), here(2026, 10, 28, 22, 15));
        assert_eq!(at("08:30"), here(2026, 10, 29, 8, 30));
        assert_eq!(at("2026-11-02 07:05"), here(2026, 11, 2, 7, 5));
        assert_eq!(at("2026-11-02T07:05:00"), here(2026, 11, 2, 7, 5));
        assert_eq!(at("25:00"), None);
        assert_eq!(at("soon"), None);
    }

    #[test]
    fn a_time_is_read_whole_or_not_at_all() {
        let now = here(2026, 10, 28, 9, 40).unwrap();
        let at = |s: &str| parse_local(s, now, Zone::Local);
        // Twelve hours: the minutes and the half of the day are read.
        assert_eq!(at("8:30pm"), here(2026, 10, 28, 20, 30));
        assert_eq!(at("08:30 PM"), here(2026, 10, 28, 20, 30));
        assert_eq!(at("12:15 am"), here(2026, 10, 29, 0, 15));
        assert_eq!(at("12 pm"), here(2026, 10, 28, 12, 0));
        assert_eq!(at("8 p.m."), here(2026, 10, 28, 20, 0));
        assert_eq!(at("2026-11-02 7:05 am"), here(2026, 11, 2, 7, 5));
        assert_eq!(at("13:00 pm"), None);
        // A part that is not a number is not 0.
        assert_eq!(at("08:xx"), None);
        assert_eq!(at("2026-11-0x 08:30"), None);
        // No 13th month, no 32nd day, no 29 February in 2027: not rolled over into another.
        assert_eq!(at("2026-13-01 08:30"), None);
        assert_eq!(at("2026-10-32 08:30"), None);
        assert_eq!(at("2027-02-29 08:30"), None);
        assert_eq!(at("2028-02-29 08:30"), here(2028, 2, 29, 8, 30));
        // Already past: no reminder for then.
        assert_eq!(at("2026-10-28 09:00"), None);
        assert_eq!(at("2025-01-01 09:00"), None);
    }

    #[test]
    fn now_says_the_day_and_the_zone() {
        let line = now_line(here(2026, 10, 28, 21, 40).unwrap(), Zone::Local);
        assert!(line.starts_with("Wednesday 2026-10-28 21:40 (UTC"), "{line}");
    }

    /// **An offset is its own clock**, whatever this machine's zone: a device at +09:00 is told its
    /// own hour, day and date, and "at 7" is 7 there (the review of round 3B, 2026-12-23).
    #[test]
    fn an_offset_says_its_own_hour_and_reads_its_own_times() {
        // 2026-10-28 12:40 UTC, a Wednesday.
        let t = 1_793_191_200;
        assert_eq!(now_line(t, Zone::Offset(0)), "Wednesday 2026-10-28 12:40 (UTC+00:00)");
        assert_eq!(now_line(t, Zone::Offset(540)), "Wednesday 2026-10-28 21:40 (UTC+09:00)");
        assert_eq!(now_line(t, Zone::Offset(-570)), "Wednesday 2026-10-28 03:10 (UTC-09:30)");
        // Past midnight there: the next day, and its weekday.
        assert_eq!(now_line(t, Zone::Offset(720)), "Thursday 2026-10-29 00:40 (UTC+12:00)");
        assert_eq!((weekday(t, Zone::Offset(720)), weekday(t, Zone::Offset(0))), (4, 3));
        // "07:00" at +09:00, where it is 21:40, is tomorrow's: 22:00 UTC today. At -05:00, where it is
        // 07:40, it has passed: tomorrow's too, 12:00 UTC tomorrow. A date and a time: that one there.
        assert_eq!(parse_local("07:00", t, Zone::Offset(540)), Some(1_793_224_800));
        assert_eq!(parse_local("07:00", t, Zone::Offset(-300)), Some(1_793_275_200));
        assert_eq!(parse_local("8pm", t, Zone::Offset(-300)), Some(1_793_188_800 + 13 * 3600));
        assert_eq!(parse_local("2026-10-29 08:30", t, Zone::Offset(540)), Some(1_793_230_200));
        assert_eq!(parse_local("2026-10-28 07:00", t, Zone::Offset(-300)), None, "already past there");
        // The calendar's arithmetic, both ways, over leap years and centuries.
        for (y, m, d) in [(1970, 1, 1), (2000, 2, 29), (2026, 12, 31), (2100, 3, 1), (2400, 2, 29)] {
            assert_eq!(civil_from_days(days_from_civil(y, m, d)), (y, m, d));
        }
        assert_eq!(days_from_civil(2026, 10, 28) * 86_400 + 12 * 3600 + 40 * 60, t as i64);
    }

    /// The same offset as this machine's, said by a device at home, is this machine's zone, with its
    /// summer time; another is the offset alone.
    #[test]
    fn an_offset_like_this_machines_is_its_zone() {
        let now = crate::store::now();
        let own = offset_at(now, Zone::Local);
        assert_eq!(Zone::of(Some(own), now), Zone::Local);
        assert_eq!(Zone::of(None, now), Zone::Local);
        assert_eq!(Zone::of(Some(own + 120), now), Zone::Offset(own + 120));
        let clock = Clock::default();
        assert_eq!(clock.zone(), Zone::Local);
        clock.set(Zone::Offset(own + 120));
        assert_eq!(clock.clone().zone(), Zone::Offset(own + 120));
    }

    /// This test again in a process of its own whose zone is `zone` -- true in that process: a
    /// process has one zone, and the other tests are in this one.
    fn in_zone(test: &str, zone: &str) -> bool {
        if std::env::var_os("SPATIPAL_TEST_ZONE").is_some() {
            return true;
        }
        let ran = std::process::Command::new(std::env::current_exe().unwrap()).args([&format!("time::tests::{test}"), "--exact"]).env("SPATIPAL_TEST_ZONE", "1").env("TZ", zone).output().unwrap();
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
        false
    }

    /// **"At 7" said the evening before the clock changes is 7 by the clock of the morning**
    /// (2026-12-27): it was 24 hours after today's 7, which that night is 6 or 8.
    #[test]
    fn a_time_of_tomorrow_is_that_time_by_tomorrows_clock() {
        if !in_zone("a_time_of_tomorrow_is_that_time_by_tomorrows_clock", "Europe/Amsterdam") {
            return;
        }
        // Summer time began on 2026-03-29 there, and ended on 2026-10-25.
        for (y, m, d) in [(2026, 3, 28), (2026, 10, 24)] {
            let evening = here(y, m, d, 21, 40).unwrap();
            assert_eq!(parse_local("07:00", evening, Zone::Local), here(y, m, d + 1, 7, 0), "{y}-{m}-{d}");
        }
        // The last of a month, and of the year.
        assert_eq!(parse_local("07:00", here(2026, 12, 31, 21, 40).unwrap(), Zone::Local), here(2027, 1, 1, 7, 0));
        assert_eq!(parse_local("07:00", 1_793_191_200, Zone::Offset(540)), Some(1_793_224_800));
    }

    /// **The zone is this machine's as it is now, not as it was when the program began**
    /// (2026-12-27): glibc's `localtime_r` reads the zone once. A Deck taken to another country, its
    /// zone set there, went on saying the old offset with every request until SpatiPal was started
    /// again: the wrong hour told, and "remind me at 7" at the old zone's 7.
    #[test]
    fn a_zone_changed_while_the_program_runs_is_the_one_it_says() {
        if !in_zone("a_zone_changed_while_the_program_runs_is_the_one_it_says", "Asia/Jakarta") {
            return;
        }
        assert_eq!(offset_here(), 420);
        std::env::set_var("TZ", "Asia/Tokyo");
        assert_eq!(offset_here(), 540);
        assert!(now_line(1_793_191_200, Zone::Local).ends_with("21:40 (UTC+09:00)"));
    }
}
