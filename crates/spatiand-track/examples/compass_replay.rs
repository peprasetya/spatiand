//! Runs the measurement on purpose (`compass.rs`) over a recording in which the head did the six
//! movements: what it would have said on the glasses.
//!
//!   cargo run -p spatiand-track --example compass_replay -- <imu.bin> <start s> [bias x y z]
//!
//! A start past the end of it asks for no movements: what ordinary wear finds by itself. With
//! YAW_CSV=<file> the seconds and the yaw go there, ten a second, and with NO_ANCHOR=1 the gyro is
//! left to itself, to hold one against the other.

use glam::DVec3;
use spatiand_hmd::ImuSample;
use spatiand_track::{AxisMap, CompassState, HeadTracker, TrackerConfig};

struct Out;
impl log::Log for Out {
    fn enabled(&self, _: &log::Metadata) -> bool { true }
    fn log(&self, r: &log::Record) { println!("{}", r.args()); }
    fn flush(&self) {}
}

fn main() {
    let _ = log::set_logger(&Out).map(|()| log::set_max_level(log::LevelFilter::Info));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bytes = std::fs::read(&args[0]).expect("readable recording");
    let n: Vec<f64> = args[1..].iter().map(|a| a.parse().expect("a number")).collect();
    let mut tracker = HeadTracker::new(AxisMap::XREAL_AIR, TrackerConfig {
        magnetic_anchor_enabled: std::env::var_os("NO_ANCHOR").is_none(),
        ..TrackerConfig::default()
    });
    let mut csv = std::env::var_os("YAW_CSV").map(|p| std::io::BufWriter::new(std::fs::File::create(p).expect("a file")));
    let mut next_row = 0.0;
    let air = spatiand_hmd::device::by_name("XREAL Air").expect("in the table");
    tracker.set_magnetometer_layout(spatiand_track::hard_iron::layout(&tracker.axes(), air.mag_axes.expect("its layout")));
    if let [_, x, y, z] = n[..] {
        tracker.preset_bias(DVec3::new(x, y, z));
    }
    let (mut first, mut last, mut started, mut next) = (None, None, false, 0.0);
    for c in bytes.chunks_exact(80) {
        let f = |i: usize| f64::from_le_bytes(c[i * 8..i * 8 + 8].try_into().unwrap());
        let sample = ImuSample {
            timestamp_ns: f(0) as u64,
            gyro: DVec3::new(f(1), f(2), f(3)),
            accel: DVec3::new(f(4), f(5), f(6)),
            mag: DVec3::new(f(7), f(8), f(9)),
            temperature_c: None,
        };
        let t = (sample.timestamp_ns - *first.get_or_insert(sample.timestamp_ns)) as f64 * 1e-9;
        if !started && t >= n[0] {
            tracker.start_compass();
            started = true;
        }
        tracker.integrate(&sample);
        if let Some(csv) = csv.as_mut().filter(|_| t >= next_row) {
            use std::io::Write;
            next_row += 0.1;
            writeln!(csv, "{t:.3},{:.4}", tracker.euler_degrees().yaw).expect("room for it");
        }
        let state = tracker.compass();
        let name = match state {
            Some(CompassState::Asking { ask, again, .. }) => Some(format!("{ask:?}{}", if again { " again" } else { "" })),
            Some(other) => Some(format!("{other:?}")),
            None => None,
        };
        if name != last {
            println!("{t:7.1} s  {}", name.clone().unwrap_or_default());
            last = name;
        }
        if t >= next {
            next += 30.0;
            let s = tracker.magnetic_status();
            println!("{t:7.1} s  yaw {:+7.1}  anchor {} {:+.1} deg off, {:.1} in doubt, turned {:+.1}", tracker.euler_degrees().yaw,
                if s.accepted { "holding" } else if s.locked { "paused" } else { "not set" }, s.error_deg, s.doubt_deg, s.turned_deg);
            println!("           bias z {:+.3}, own field {:?}, wear {:?}", tracker.gyro_bias().z, tracker.hard_iron().map(|h| h.offset), s.fit);
        }
    }
}
