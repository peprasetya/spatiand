//! Whether the glasses are on a head: their own wear sensor's word, and whether they lie still.
//!
//! Neither is enough alone. The wear sensor of the XREAL Air has said "taken off" on a face and
//! "worn" in the hands (docs/xreal-air.md), and other glasses may have none. The motion sensor
//! knows a table from a head: a head is never still, its pulse and its breath move it. So the
//! glasses are **off** when their sensor says so *or* when they lie still, and what comes of it is
//! told apart, for the log and for whoever is to be told why.
//!
//! No clock and no timer: it is fed by the samples that arrive anyway and counts them. With none
//! arriving -- the glasses unplugged -- it says nothing new.

use glam::DVec3;
use spatiand_hmd::ImuSample;

/// Samples averaged into one reading, 1 kHz into 50 Hz, and readings in a second: how the figures
/// below were measured. A second is so many samples, not so much time.
const SAMPLES_IN_READING: u32 = 20;
const READINGS_IN_SECOND: u32 = 50;

/// A second is still when the gyro's scatter about its own mean is under this, in deg/s...
///
/// Measured on 2026-12-28 on recordings of the buddy's glasses: over 1,500 seconds worn, sitting at
/// work, the stillest second read 0.32; lying, they read down to 0.03. This is about three times
/// from either.
const STILL_GYRO_DPS: f64 = 0.12;
/// ...and the accelerometer's under this, in thousandths of g. Worn never under 3.2, lying down to 0.7.
const STILL_ACCEL_MG: f64 = 1.8;
/// Seconds on end that have to be still.
const STILL_SECONDS: u32 = 10;
/// The same as a time, for those who have to tell what was before the glasses were laid down.
pub const LIES_AFTER: std::time::Duration = std::time::Duration::from_secs(STILL_SECONDS as u64);

/// A sensor is never without noise: scatter under this, in either's unit, is no reading of one but
/// samples made up (`NullHmd`, the phone's stand-in glasses) or one that has stopped measuring, and
/// says nothing of a table.
const NO_SENSOR: f64 = 1e-6;

/// Why the glasses are taken to be off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Off {
    /// Their own wear sensor says that they were taken off.
    Sensor,
    /// They lie still, as on no head.
    Lying,
}

/// What a sample or the sensor's word changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// They went off. Also said as they come to lie still when their sensor had them off already:
    /// it may have been wrong, and they are laid down only now.
    Off(Off),
    /// Neither says so any longer.
    On,
}

/// How much one second's samples scattered about their own mean: a steady turn, a gyro's offset and
/// gravity are no scatter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scatter {
    pub gyro_dps: f64,
    pub accel_mg: f64,
}

impl Scatter {
    fn still(&self) -> bool {
        self.of_the_rule() < 1.0 && self.gyro_dps > NO_SENSOR && self.accel_mg > NO_SENSOR
    }

    /// The greater of the two as a share of what is still: under one, it is.
    fn of_the_rule(&self) -> f64 {
        (self.gyro_dps / STILL_GYRO_DPS).max(self.accel_mg / STILL_ACCEL_MG)
    }
}

/// Of one sensor: the reading being averaged, and the sums of the second's.
#[derive(Debug, Clone, Copy, Default)]
struct Sums {
    reading: DVec3,
    sum: DVec3,
    squares: f64,
}

impl Sums {
    fn reading_done(&mut self) {
        let mean = self.reading / f64::from(SAMPLES_IN_READING);
        self.reading = DVec3::ZERO;
        self.sum += mean;
        self.squares += mean.length_squared();
    }

    fn scatter(&self) -> f64 {
        let n = f64::from(READINGS_IN_SECOND);
        // Never below nothing by rounding; a sample that is no number stays none, and is not still.
        let variance = self.squares / n - (self.sum / n).length_squared();
        if variance < 0.0 { 0.0 } else { variance.sqrt() }
    }
}

/// See the module. One for each room, beside its tracker: [`Wear::sample`] for each of the motion
/// sensor's, [`Wear::sensor`] for each `HmdEvent::Worn`, [`Wear::forget`] as glasses are opened.
#[derive(Debug, Default)]
pub struct Wear {
    samples: u32,
    readings: u32,
    gyro: Sums,
    accel: Sums,
    /// Seconds still on end, up to those it takes.
    still_for: u32,
    /// The wear sensor's last word was "taken off". It speaks only as that changes.
    sensor_off: bool,
    /// The stillest second since [`Wear::stillest`] was last asked.
    stillest: Option<Scatter>,
}

impl Wear {
    /// Whether the glasses are off, and by what. By their sensor first, where both say so.
    pub fn off(&self) -> Option<Off> {
        if self.sensor_off {
            Some(Off::Sensor)
        } else {
            self.lying().then_some(Off::Lying)
        }
    }

    fn lying(&self) -> bool {
        self.still_for >= STILL_SECONDS
    }

    /// One sample of the motion sensor's, in whatever axes: only lengths are looked at.
    pub fn sample(&mut self, sample: &ImuSample) -> Option<Change> {
        self.gyro.reading += sample.gyro;
        self.accel.reading += sample.accel;
        self.samples += 1;
        if self.samples < SAMPLES_IN_READING {
            return None;
        }
        self.samples = 0;
        self.gyro.reading_done();
        self.accel.reading_done();
        self.readings += 1;
        if self.readings < READINGS_IN_SECOND {
            return None;
        }
        self.readings = 0;
        let (gyro, accel) = (std::mem::take(&mut self.gyro), std::mem::take(&mut self.accel));
        self.second(Scatter { gyro_dps: gyro.scatter(), accel_mg: accel.scatter() * 1000.0 })
    }

    fn second(&mut self, scatter: Scatter) -> Option<Change> {
        if self.stillest.is_none_or(|s| scatter.of_the_rule() < s.of_the_rule()) {
            self.stillest = Some(scatter);
        }
        let lay = self.lying();
        self.still_for = if scatter.still() { (self.still_for + 1).min(STILL_SECONDS) } else { 0 };
        if lay == self.lying() {
            return None;
        }
        let how = format!("{:.3} deg/s, {:.2} mg", scatter.gyro_dps, scatter.accel_mg);
        match (lay, self.lying()) {
            (false, true) => {
                let already = if self.sensor_off { ", and were off by their own sensor already" } else { "" };
                log::info!("the glasses are off: they have lain still for {STILL_SECONDS} s ({how}){already}");
                Some(Change::Off(Off::Lying))
            }
            (true, false) if self.sensor_off => {
                log::info!("the glasses were moved ({how}), and are off by their own sensor still");
                None
            }
            (true, false) => {
                log::info!("the glasses are on again: they were moved ({how})");
                Some(Change::On)
            }
            _ => None,
        }
    }

    /// The wear sensor's word, `HmdEvent::Worn`'s.
    pub fn sensor(&mut self, worn: bool) -> Option<Change> {
        let was = self.off();
        self.sensor_off = !worn;
        match (was, self.off()) {
            (None, Some(why)) => {
                log::info!("the glasses are off: their own sensor says that they were taken off");
                Some(Change::Off(why))
            }
            (Some(_), None) => {
                log::info!("the glasses are on again: their own sensor says that they are worn");
                Some(Change::On)
            }
            _ => None,
        }
    }

    /// Glasses were opened: what was known was of others, or of these before they were unplugged.
    pub fn forget(&mut self) -> Option<Change> {
        let was = std::mem::take(self).off();
        was.map(|_| Change::On)
    }

    /// The stillest second since this was last asked, for the log: how far a worn head stays from
    /// what counts as lying.
    pub fn stillest(&mut self) -> Option<Scatter> {
        self.stillest.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made-up glasses: a second at a time, their readings scattered by so much about a mean that
    /// may turn or be tilted. What a second scatters by is exact: a wave of whole turns.
    #[derive(Default)]
    struct Glasses {
        wear: Wear,
        /// deg/s and g that every sample has besides.
        steady: (DVec3, DVec3),
    }

    impl Glasses {
        /// `seconds` of samples with this scatter: what changed, and after how many of them.
        fn read(&mut self, seconds: u32, gyro_dps: f64, accel_mg: f64) -> Vec<(u32, Change)> {
            let mut changes = Vec::new();
            for second in 0..seconds {
                for i in 0..SAMPLES_IN_READING * READINGS_IN_SECOND {
                    let turn = std::f64::consts::TAU * f64::from(i / SAMPLES_IN_READING) / f64::from(READINGS_IN_SECOND) * 3.0;
                    let about = DVec3::new(turn.sin(), turn.cos(), 0.0);
                    let sample = ImuSample {
                        timestamp_ns: 0,
                        gyro: self.steady.0 + about * gyro_dps,
                        accel: self.steady.1 + DVec3::Z + about * accel_mg / 1000.0,
                        mag: DVec3::ZERO,
                        temperature_c: None,
                    };
                    changes.extend(self.wear.sample(&sample).map(|c| (second + 1, c)));
                }
            }
            changes
        }
    }

    const LAID: Change = Change::Off(Off::Lying);

    #[test]
    fn a_worn_head_never_lies_however_long_it_is_still() {
        let mut worn = Glasses::default();
        // The stillest second of 1,500 worn, for ten minutes; then either sensor alone as still as a table.
        assert_eq!(worn.read(600, 0.33, 3.3), []);
        assert_eq!(worn.read(60, 0.03, 3.3), []);
        assert_eq!(worn.read(60, 0.33, 0.8), []);
        assert_eq!(worn.wear.off(), None);
    }

    #[test]
    fn laid_down_they_lie_after_ten_seconds_and_no_sooner() {
        let mut laid = Glasses::default();
        laid.read(20, 0.5, 6.0);
        assert_eq!(laid.read(9, 0.03, 0.8), []);
        assert_eq!(laid.wear.off(), None);
        assert_eq!(laid.read(1, 0.03, 0.8), [(1, LAID)]);
        assert_eq!(laid.wear.off(), Some(Off::Lying));
        // Said once, however long they lie; and the first second they are moved.
        assert_eq!(laid.read(600, 0.03, 0.8), []);
        assert_eq!(laid.read(3, 0.5, 6.0), [(1, Change::On)]);
        assert_eq!(laid.wear.off(), None);
    }

    #[test]
    fn one_second_of_movement_starts_the_count_again() {
        let mut laid = Glasses::default();
        assert_eq!(laid.read(9, 0.03, 0.8), []);
        assert_eq!(laid.read(1, 0.2, 0.8), []);
        assert_eq!(laid.read(9, 0.03, 0.8), []);
        assert_eq!(laid.read(1, 0.03, 2.5), []);
        assert_eq!(laid.read(12, 0.03, 0.8), [(10, LAID)]);
    }

    #[test]
    fn a_steady_turn_and_a_steady_offset_are_no_scatter() {
        // What these glasses read at rest, lying on their side; and on something that turns.
        for gyro in [DVec3::new(0.86, 0.59, -0.77), DVec3::new(0.0, 0.0, 30.0)] {
            let mut laid = Glasses { steady: (gyro, DVec3::new(0.7, -0.2, -0.3)), ..Default::default() };
            assert_eq!(laid.read(10, 0.03, 0.8), [(10, LAID)]);
        }
    }

    #[test]
    fn with_no_samples_nothing_is_said_and_new_glasses_are_begun_with_afresh() {
        let mut wear = Wear::default();
        assert_eq!((wear.off(), wear.stillest()), (None, None));
        assert_eq!(wear.forget(), None);
        let mut laid = Glasses::default();
        laid.read(10, 0.03, 0.8);
        assert_eq!(laid.wear.forget(), Some(Change::On));
        assert_eq!(laid.wear.off(), None);
        assert_eq!(laid.read(9, 0.03, 0.8), []);
        // Samples that are always the same are no sensor's, nor is one that is no number.
        assert_eq!(Glasses::default().read(60, 0.0, 0.0), []);
        assert_eq!(Glasses::default().read(60, f64::NAN, 0.8), []);
    }

    #[test]
    fn the_glasses_own_sensor_has_them_off_and_on() {
        let mut glasses = Glasses::default();
        // Worn is what they are taken to be: nothing new.
        assert_eq!(glasses.wear.sensor(true), None);
        assert_eq!(glasses.wear.sensor(false), Some(Change::Off(Off::Sensor)));
        assert_eq!(glasses.wear.sensor(false), None);
        assert_eq!(glasses.wear.off(), Some(Off::Sensor));
        assert_eq!(glasses.wear.sensor(true), Some(Change::On));
        assert_eq!(glasses.wear.off(), None);
    }

    #[test]
    fn they_are_off_while_either_says_so() {
        let mut glasses = Glasses::default();
        glasses.wear.sensor(false);
        // Off by the sensor, then laid down: said, as the sensor may have been wrong until now.
        assert_eq!(glasses.read(12, 0.03, 0.8), [(10, LAID)]);
        // Lying, whatever the sensor says and unsays.
        assert_eq!(glasses.wear.sensor(true), None);
        assert_eq!(glasses.wear.off(), Some(Off::Lying));
        assert_eq!(glasses.wear.sensor(false), None);
        // Moved, and off by the sensor still; and then neither.
        assert_eq!(glasses.read(2, 0.5, 6.0), []);
        assert_eq!(glasses.wear.off(), Some(Off::Sensor));
        assert_eq!(glasses.wear.sensor(true), Some(Change::On));
    }

    #[test]
    fn the_stillest_second_is_told_once() {
        let mut worn = Glasses::default();
        for (gyro, accel) in [(0.9, 9.0), (0.36, 4.5), (0.4, 9.0)] {
            worn.read(1, gyro, accel);
        }
        let stillest = worn.wear.stillest().unwrap();
        assert!((stillest.gyro_dps - 0.36).abs() < 1e-6 && (stillest.accel_mg - 4.5).abs() < 1e-6, "{stillest:?}");
        assert_eq!(worn.wear.stillest(), None);
    }
}
