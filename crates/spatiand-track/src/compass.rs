//! Measuring the magnetometer on purpose: six slow looks around, asked for one at a time.
//!
//! [`crate::hard_iron`] measures the glasses' own field while they are worn, and on a real head
//! it does not decide: ordinary wear turns the head left and right and very little else, and
//! with one direction of turning several of the 24 axis arrangements explain the readings about
//! equally well. In simulation, turning about one axis only picked the right arrangement one time
//! in ten; 30 degrees each way, 20 up and down and 15 of tilt picked it every time in an even
//! field. So the head is asked to do that once, and the answer is kept.
//!
//! The model is the same, `R · (P·m − c) = F`, over the whole run instead of over windows of it,
//! with one addition: `F` may turn at a steady rate. The gyro's bias is exactly what is in doubt
//! on a head whose room is turning, and over twenty seconds a stale one bends `F` by degrees.
//!
//! What it says is believed only if it is clear, because a wrong answer is worse than none: the
//! anchor would then steer the room. Besides leaving little unexplained and beating the next
//! arrangement, the same arrangement has to win with any one of the six movements left out, and
//! the offset has to stay where it is when that is done. A magnet beside the head bends the
//! readings in a way one fit can partly absorb; it does not absorb it the same way six times.
//!
//! No clocks and no words in here: time is what the samples say it is, and the room says the
//! rest (`crates/spatiand/src/compass.rs`).

use glam::{DMat3, DQuat, DVec3};

use crate::hard_iron::{arrangements, plausible, HardIron, Layout};

/// One sample every this many seconds, as the fit made during wear.
const SAMPLE_EVERY_S: f64 = 0.02;
/// Turning faster than this, in deg/s, is not measured by: the magnetometer and the gyro are not
/// read at the same instant, and ten milliseconds at this speed is already half a degree.
const TOO_FAST_DPS: f64 = 60.0;
/// How far each movement goes, in degrees.
const YAW_DEG: f64 = 30.0;
const PITCH_DEG: f64 = 20.0;
const TILT_DEG: f64 = 15.0;
/// How much further the second time round.
const FURTHER: f64 = 1.3;
/// Times round before it is given up.
const ROUNDS: u32 = 2;
/// Samples a movement needs before it counts, however far it went: half a second.
const MIN_PER_MOVE: usize = 25;
/// This long on one movement and nobody is doing it.
const PATIENCE_S: f64 = 20.0;
/// With no readings at all by now there will be none.
const FIRST_READING_S: f64 = 3.0;
/// A reading this far from the middle of its neighbours, in gauss, is a glitch: the head turns the
/// field by a hundredth of a gauss between two samples at the most.
const GLITCH_GAUSS: f64 = 0.05;

// What makes an answer clear. From 12,000 simulated runs, among them ones beside a laptop or with
// the field nearly vertical.
/// The field left must be steady to within this share of its own size.
const MAX_LEFT_OVER: f64 = 0.12;
/// The best arrangement must beat the next by this factor...
const DECISIVE: f64 = 0.7;
/// ...and still by this one with any one movement left out.
const DECISIVE_WITHOUT_ONE: f64 = 0.85;
/// How far leaving one movement out may move the answer, as degrees of heading. The same with the
/// layout known: beside a magnet the offset comes out about twice this far wrong. (The buddy's own
/// glasses, 13 to 17 here, are refused by it; ordinary wear, which has more to go by, settles them.)
const MAX_SPREAD_DEG: f64 = 4.0;
/// Under this share of the field lying flat there is hardly a heading in it.
const MIN_FLAT_SHARE: f64 = 0.25;
/// Earth's field, with room for what a building does to it.
const FIELD_GAUSS: std::ops::RangeInclusive<f64> = 0.1..=1.0;

/// One movement asked for. The room says it in words; this only knows which one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Left,
    Right,
    Up,
    Down,
    /// Left ear towards the left shoulder.
    TiltLeft,
    /// Right ear towards the right shoulder.
    TiltRight,
}

impl Ask {
    pub const ALL: [Ask; 6] = [Ask::Left, Ask::Right, Ask::Up, Ask::Down, Ask::TiltLeft, Ask::TiltRight];

    /// How much of the movement the head has done, 1 being all, from where it began.
    /// X forward, Y left, Z up: turning about +Y tips the nose down, about +X lifts the left ear.
    fn share(self, start: [f64; 3], now: [f64; 3]) -> f64 {
        let turn = |i: usize| {
            let d = (now[i] - start[i]).to_degrees();
            (d + 180.0).rem_euclid(360.0) - 180.0
        };
        match self {
            Ask::Left => turn(0) / YAW_DEG,
            Ask::Right => -turn(0) / YAW_DEG,
            Ask::Up => -turn(1) / PITCH_DEG,
            Ask::Down => turn(1) / PITCH_DEG,
            Ask::TiltLeft => -turn(2) / TILT_DEG,
            Ask::TiltRight => turn(2) / TILT_DEG,
        }
    }
}

/// Why a measurement was refused. Whatever was in use before is still in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unclear {
    /// The glasses sent no magnetometer readings worth the name.
    NoReadings,
    /// The movements never came: too long without one.
    TooLong,
    /// The field changed as the head moved: something magnetic is near.
    UnevenField,
    /// More than one answer explains the readings.
    Undecided,
}

/// Where a run of the measurement stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CompassState {
    /// A movement is asked for: `ask` is number `step` (from 1) of `steps`, and `reach`, 0 to 1,
    /// is how much of it the head has done. `again` once the first time round was not enough
    /// and it is being asked a little further. `too_fast` while the head turns too quickly to
    /// measure by.
    Asking {
        ask: Ask,
        step: usize,
        steps: usize,
        reach: f64,
        again: bool,
        too_fast: bool,
    },
    /// Measured, and in use from this moment.
    Measured { fit: HardIron },
    /// Refused; nothing was changed.
    Unclear(Unclear),
}

struct Sample {
    r: DMat3,
    m: DVec3,
    t: f64,
    movement: usize,
}

/// One run of the measurement. Fed by [`crate::HeadTracker::integrate`].
pub(crate) struct CompassRun {
    /// Yaw, pitch and roll where it began: the movements are measured from there.
    start: Option<[f64; 3]>,
    movement: usize,
    round: u32,
    reach: f64,
    too_fast: bool,
    in_movement: usize,
    movement_age: f64,
    age: f64,
    since_sample: f64,
    samples: Vec<Sample>,
    ended: Option<CompassState>,
    layout: Option<Layout>,
}

impl CompassRun {
    pub(crate) fn new(layout: Option<Layout>) -> Self {
        Self {
            start: None,
            movement: 0,
            round: 1,
            reach: 0.0,
            too_fast: false,
            in_movement: 0,
            movement_age: 0.0,
            age: 0.0,
            since_sample: 0.0,
            samples: Vec::new(),
            ended: None,
            layout,
        }
    }

    pub(crate) fn is_asking(&self) -> bool {
        self.ended.is_none()
    }

    pub(crate) fn state(&self) -> CompassState {
        self.ended.unwrap_or(CompassState::Asking {
            ask: Ask::ALL[self.movement],
            step: self.movement + 1,
            steps: Ask::ALL.len(),
            reach: self.reach,
            again: self.round > 1,
            too_fast: self.too_fast,
        })
    }

    /// Fold in one IMU sample: where the gyro and gravity say the head points, how fast it turns,
    /// and the raw magnetometer reading in the gyro's frame. The answer, on the sample that
    /// settles it.
    pub(crate) fn feed(&mut self, q: DQuat, rate_dps: f64, raw_mag: DVec3, dt: f64) -> Option<HardIron> {
        if self.ended.is_some() {
            return None;
        }
        let (yaw, pitch, roll) = q.to_euler(glam::EulerRot::ZYX);
        let now = [yaw, pitch, roll];
        let start = *self.start.get_or_insert(now);
        self.age += dt;
        self.movement_age += dt;
        self.since_sample += dt;
        self.too_fast = rate_dps > TOO_FAST_DPS;

        if self.since_sample >= SAMPLE_EVERY_S {
            self.since_sample = 0.0;
            if !self.too_fast && plausible(raw_mag) {
                self.in_movement += 1;
                self.samples.push(Sample {
                    r: DMat3::from_quat(q),
                    m: raw_mag,
                    t: self.age,
                    movement: self.movement,
                });
            }
        }
        if self.samples.is_empty() && self.age > FIRST_READING_S {
            return self.end(Err(Unclear::NoReadings));
        }

        let far = if self.round > 1 { FURTHER } else { 1.0 };
        let share = Ask::ALL[self.movement].share(start, now) / far;
        self.reach = self.reach.max(share).clamp(0.0, 1.0);
        if self.reach < 1.0 || self.in_movement < MIN_PER_MOVE {
            if self.movement_age > PATIENCE_S {
                return self.end(Err(Unclear::TooLong));
            }
            return None;
        }
        self.movement += 1;
        self.reach = 0.0;
        self.in_movement = 0;
        self.movement_age = 0.0;
        if self.movement < Ask::ALL.len() {
            return None;
        }
        self.movement = 0;
        match settle(&self.samples, self.layout) {
            Err(why) if self.round < ROUNDS => {
                log::info!("the magnetometer is not settled yet ({why:?}); asking once more");
                self.round += 1;
                None
            }
            settled => self.end(settled),
        }
    }

    fn end(&mut self, settled: Result<HardIron, Unclear>) -> Option<HardIron> {
        self.ended = Some(match settled {
            Ok(fit) => CompassState::Measured { fit },
            Err(why) => CompassState::Unclear(why),
        });
        self.samples = Vec::new();
        settled.ok()
    }
}

/// The sums over some of the samples from which every arrangement can be solved. They add up, so
/// leaving a movement out is adding the other five.
#[derive(Clone, Copy)]
struct Sums {
    n: f64,
    /// Σ R and Σ t·R
    r: [DMat3; 2],
    /// Σ R[a][i]·m[j], and the same times t
    rm: [[[[f64; 3]; 3]; 3]; 2],
    m: DVec3,
    mm: f64,
    t: f64,
    tt: f64,
}

impl Sums {
    const NONE: Sums = Sums {
        n: 0.0,
        r: [DMat3::ZERO; 2],
        rm: [[[[0.0; 3]; 3]; 3]; 2],
        m: DVec3::ZERO,
        mm: 0.0,
        t: 0.0,
        tt: 0.0,
    };

    fn add(&mut self, s: &Sample, t: f64) {
        self.n += 1.0;
        for (k, w) in [1.0, t].into_iter().enumerate() {
            self.r[k] += s.r * w;
            for a in 0..3 {
                for i in 0..3 {
                    for j in 0..3 {
                        self.rm[k][a][i][j] += w * s.r.col(i)[a] * s.m[j];
                    }
                }
            }
        }
        self.m += s.m;
        self.mm += s.m.length_squared();
        self.t += t;
        self.tt += t * t;
    }

    fn plus(mut self, o: &Sums) -> Sums {
        self.n += o.n;
        for k in 0..2 {
            self.r[k] += o.r[k];
            for a in 0..3 {
                for i in 0..3 {
                    for j in 0..3 {
                        self.rm[k][a][i][j] += o.rm[k][a][i][j];
                    }
                }
            }
        }
        self.m += o.m;
        self.mm += o.mm;
        self.t += o.t;
        self.tt += o.tt;
        self
    }

    /// The offset and the field for one arrangement by least squares, eight unknowns: the offset,
    /// the field, and how fast the field turns in the level plane. `(left over, offset, field)`.
    fn solve(&self, arrangement: &HardIron) -> Option<(f64, DVec3, DVec3)> {
        let mut a = [[0.0; 9]; 8];
        for i in 0..3 {
            a[i][i] = self.n;
            a[3 + i][3 + i] = self.n;
            let (axis, sign) = arrangement.axes[i];
            a[i][8] = sign * self.m[axis];
            for w in 0..3 {
                a[i][3 + w] = self.r[0].col(i)[w];
                a[3 + w][i] = self.r[0].col(i)[w];
                a[3 + w][8] += sign * self.rm[0][w][i][axis];
                if w < 2 {
                    a[i][6 + w] = self.r[1].col(i)[w];
                    a[6 + w][i] = self.r[1].col(i)[w];
                    a[6 + w][8] += sign * self.rm[1][w][i][axis];
                }
            }
        }
        for w in 0..2 {
            a[3 + w][6 + w] = self.t;
            a[6 + w][3 + w] = self.t;
            a[6 + w][6 + w] = self.tt;
        }
        let rhs: Vec<f64> = a.iter().map(|row| row[8]).collect();
        let x = eliminate(a)?;
        // An arrangement only reorders a reading, so Σ|P·m|² is Σ|m|² whichever it is.
        let squares = self.mm - x.iter().zip(&rhs).map(|(x, r)| x * r).sum::<f64>();
        let field = DVec3::new(x[3], x[4], x[5]);
        let left_over = (squares.max(0.0) / self.n).sqrt() / field.length().max(1e-6);
        Some((left_over, DVec3::new(x[0], x[1], x[2]), field))
    }

    /// Every arrangement, the one that leaves least first.
    fn ranked(&self, all: &[HardIron]) -> Option<Vec<(f64, HardIron, DVec3)>> {
        let mut ranked = Vec::with_capacity(all.len());
        for arrangement in all {
            let (left_over, offset, field) = self.solve(arrangement)?;
            ranked.push((left_over, HardIron { offset, ..*arrangement }, field));
        }
        ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
        Some(ranked)
    }
}

/// Gaussian elimination with pivoting on eight equations. `None` if they do not settle it.
fn eliminate(mut a: [[f64; 9]; 8]) -> Option<[f64; 8]> {
    for col in 0..8 {
        let pivot = (col..8).max_by(|x, y| a[*x][col].abs().total_cmp(&a[*y][col].abs()))?;
        a.swap(col, pivot);
        if a[col][col].abs() < 1e-9 {
            return None;
        }
        for row in 0..8 {
            if row != col {
                let k = a[row][col] / a[col][col];
                for j in col..9 {
                    a[row][j] -= k * a[col][j];
                }
            }
        }
    }
    Some(std::array::from_fn(|i| a[i][8] / a[i][i]))
}

/// The answer the samples give, or why they do not give one.
fn settle(samples: &[Sample], known: Option<Layout>) -> Result<HardIron, Unclear> {
    let middle = |i: usize, axis: usize| {
        let mut near: Vec<f64> =
            samples[i.saturating_sub(2)..(i + 3).min(samples.len())].iter().map(|s| s.m[axis]).collect();
        near.sort_by(f64::total_cmp);
        near[near.len() / 2]
    };
    let from = samples.first().map_or(0.0, |s| s.t);
    let half = samples.last().map_or(0.0, |s| s.t - from) / 2.0;
    let mut each = [Sums::NONE; Ask::ALL.len()];
    for (i, s) in samples.iter().enumerate() {
        if (0..3).all(|axis| (s.m[axis] - middle(i, axis)).abs() < GLITCH_GAUSS) {
            // Tens of seconds from the middle, so that the sums are all of a size.
            each[s.movement].add(s, (s.t - from - half) / 10.0);
        }
    }
    if each.iter().any(|m| m.n < MIN_PER_MOVE as f64 / 2.0) {
        return Err(Unclear::NoReadings);
    }
    let all = arrangements(known);
    let without = |left_out: usize| {
        each.iter()
            .enumerate()
            .filter(|(i, _)| *i != left_out)
            .fold(Sums::NONE, |sum, (_, m)| sum.plus(m))
    };
    let ranked = without(usize::MAX).ranked(&all).ok_or(Unclear::Undecided)?;
    let (left_over, fit, field) = ranked[0];
    let over_next = |ranked: &[(f64, HardIron, DVec3)]| ranked.get(1).map_or(0.0, |next| ranked[0].0 / next.0.max(1e-12));
    let ratio = over_next(&ranked);
    let flat = field.truncate().length();

    let mut offsets = Vec::new();
    let mut without_one: f64 = 0.0;
    let mut agree = 0;
    for i in 0..each.len() {
        let ranked = without(i).ranked(&all).ok_or(Unclear::Undecided)?;
        agree += usize::from(ranked[0].1.axes == fit.axes);
        without_one = without_one.max(over_next(&ranked));
        if let Some((_, same, _)) = ranked.iter().find(|r| r.1.axes == fit.axes) {
            offsets.push(same.offset);
        }
    }
    // The jackknife's standard error: how uncertain the offset is, told from how it moves.
    let k = offsets.len() as f64;
    let mean = offsets.iter().sum::<DVec3>() / k;
    let spread = (offsets.iter().map(|o| (*o - mean).length_squared()).sum::<f64>() * (k - 1.0) / k).sqrt();
    let spread_deg = (spread / flat.max(1e-6)).to_degrees();

    log::info!(
        "magnetometer looked at on purpose: axes {}, own field {:+.3} {:+.3} {:+.3} G, Earth {:.3} G \
         ({:.0}% of it level), {:.1}% left over, {ratio:.2} of the next best, the same {agree} times of \
         {} with a movement left out ({without_one:.2}), sure to {spread_deg:.1} deg",
        fit.axes_summary(),
        fit.offset.x,
        fit.offset.y,
        fit.offset.z,
        field.length(),
        100.0 * flat / field.length().max(1e-6),
        100.0 * left_over,
        each.len(),
    );
    if !FIELD_GAUSS.contains(&field.length()) || left_over > MAX_LEFT_OVER {
        return Err(Unclear::UnevenField);
    }
    if ratio > DECISIVE
        || agree < each.len()
        || without_one > DECISIVE_WITHOUT_ONE
        || flat < MIN_FLAT_SHARE * field.length()
    {
        return Err(Unclear::Undecided);
    }
    if spread_deg > MAX_SPREAD_DEG {
        return Err(Unclear::UnevenField);
    }
    Ok(fit)
}

/// A simulated head that does what it is asked, through the tracker itself.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AxisMap, FitState, HeadTracker, TrackerConfig};
    use spatiand_hmd::ImuSample;

    const DT: f64 = 0.001;
    const BIAS: DVec3 = DVec3::new(0.85, 0.57, -0.74);
    /// Java's field: 0.45 G, pointing up by 32 degrees.
    const FIELD: DVec3 = DVec3::new(0.34, 0.17, 0.24);

    /// What is wrong with the place.
    #[derive(Clone, Copy, Default)]
    struct Room {
        /// Gauss per metre along the way the head moves: a building's iron.
        slope: f64,
        /// A magnet this strong, in gauss at the head's middle, 35 cm in front.
        magnet: f64,
        no_magnetometer: bool,
    }

    struct Head {
        tracker: HeadTracker,
        truth: HardIron,
        room: Room,
        t: f64,
        /// Yaw, pitch, roll in degrees, and how fast they change.
        at: [f64; 3],
        speed: [f64; 3],
        q: DQuat,
        seed: u64,
        /// Lying on a table: nothing sways.
        table: bool,
    }

    impl Head {
        fn new(truth: HardIron, stale: f64, room: Room) -> Self {
            let mut tracker = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
            tracker.preset_bias(BIAS + DVec3::new(0.0, 0.0, stale));
            Head { tracker, truth, room, t: 0.0, at: [0.0; 3], speed: [0.0; 3], q: DQuat::IDENTITY, seed: 0x9E3779B97F4A7C15, table: false }
        }

        fn noise(&mut self) -> f64 {
            // Two of them: near enough a bell.
            (0..2).map(|_| {
                self.seed ^= self.seed << 13;
                self.seed ^= self.seed >> 7;
                self.seed ^= self.seed << 17;
                self.seed as f64 / u64::MAX as f64 - 0.5
            }).sum::<f64>() * 2.45
        }

        /// What the raw magnetometer reads with the head turned to `q`.
        fn raw(&self, q: DQuat) -> DVec3 {
            // The glasses are ten centimetres in front of the neck and eight above it.
            let arm = DVec3::new(0.10, 0.0, 0.08);
            let moved = q * arm - arm;
            let mut field = FIELD + DVec3::new(moved.x, moved.y, -2.0 * moved.z) * self.room.slope;
            let away = moved - DVec3::new(0.35, 0.05, -0.1);
            let u = away.normalize();
            let pole = DVec3::new(0.3, 0.9, 0.3).normalize();
            field += (u * 3.0 * pole.dot(u) - pole) * self.room.magnet * (0.37 / away.length()).powi(3);
            let arranged = q.inverse() * field + self.truth.offset;
            let mut raw = DVec3::ZERO;
            for (row, (axis, sign)) in self.truth.axes.iter().enumerate() {
                raw[*axis] = arranged[row] * sign;
            }
            raw
        }

        /// One millisecond towards `want` degrees, no faster than `limit` deg/s, with the sway no
        /// head is without.
        fn step(&mut self, want: [f64; 3], limit: f64) {
            self.t += DT;
            let t = self.t;
            for i in 0..3 {
                let speed = (2.5 * (want[i] - self.at[i])).clamp(-limit, limit);
                self.speed[i] += (speed - self.speed[i]) * DT * 8.0;
                self.at[i] += self.speed[i] * DT;
            }
            let still = if self.table { 0.0 } else { 1.0 };
            let sway = |f: f64, p: f64| (t * f * std::f64::consts::TAU + p).sin() * still;
            let q = DQuat::from_rotation_z((self.at[0] + 0.4 * sway(0.25, 0.0)).to_radians())
                * DQuat::from_rotation_y((self.at[1] + 0.3 * sway(0.25, 2.0)).to_radians())
                * DQuat::from_rotation_x((self.at[2] + 0.2 * sway(0.3, 0.5)).to_radians());
            let (axis, angle) = (self.q.inverse() * q).to_axis_angle();
            self.q = q;
            let count = (t / DT).round() as u64;
            let grain = |g: f64| (g * 2048.0).round() / 2048.0;
            let mag = if self.room.no_magnetometer {
                DVec3::ZERO
            } else if count % 700 == 0 {
                DVec3::splat(-16.0)
            } else {
                let m = self.raw(q);
                let n = DVec3::new(self.noise(), self.noise(), self.noise()) * 0.004;
                (m + n).to_array().map(grain).into()
            };
            let gyro = axis * angle.to_degrees() / DT
                + BIAS
                + DVec3::new(self.noise(), self.noise(), self.noise()) * 0.1;
            self.tracker.integrate(&ImuSample {
                timestamp_ns: count * 1_000_000,
                gyro,
                accel: q.inverse() * DVec3::Z,
                mag,
                temperature_c: None,
            });
        }

        /// Does what it is asked until there is an answer; how long that took.
        fn measured(&mut self) -> (CompassState, f64) {
            for _ in 0..2000 {
                self.step([0.0; 3], 25.0);
            }
            self.tracker.start_compass();
            let began = self.t;
            while let Some(CompassState::Asking { ask, again, .. }) = self.tracker.compass() {
                let far = if again { 1.5 } else { 1.15 };
                let want = match ask {
                    Ask::Left => [YAW_DEG * far, 0.0, 0.0],
                    Ask::Right => [-YAW_DEG * far, 0.0, 0.0],
                    Ask::Up => [0.0, -PITCH_DEG * far, 0.0],
                    Ask::Down => [0.0, PITCH_DEG * far, 0.0],
                    // Nobody tilts without turning a little.
                    Ask::TiltLeft => [6.0, 0.0, -TILT_DEG * far],
                    Ask::TiltRight => [-6.0, 0.0, TILT_DEG * far],
                };
                self.step(want, 25.0);
                assert!(self.t - began < 100.0, "it never ended");
            }
            (self.tracker.compass().expect("it says how it ended"), self.t - began)
        }

        /// The most the field's heading moves, in degrees, as the head looks about, seen through
        /// `fit`: what the anchor would steer by. Nothing, for a right one in an even field.
        fn heading_error(&self, fit: HardIron) -> f64 {
            let heading = |yaw: f64, pitch: f64| {
                let q = DQuat::from_rotation_z(yaw.to_radians()) * DQuat::from_rotation_y(pitch.to_radians());
                let world = q * fit.apply(self.raw(q));
                world.y.atan2(world.x).to_degrees()
            };
            let straight = heading(0.0, 0.0);
            let mut worst: f64 = 0.0;
            for yaw in [-40.0, -20.0, 0.0, 20.0, 40.0] {
                for pitch in [-15.0, 0.0, 15.0] {
                    let off = (heading(yaw, pitch) - straight + 180.0).rem_euclid(360.0) - 180.0;
                    worst = worst.max(off.abs());
                }
            }
            worst
        }

        /// A quarter of an hour at a desk: to one side and the other, hardly up or down. How far
        /// yaw is off at the end, in degrees, from what it was once the anchor had had time to
        /// take hold.
        fn desk(&mut self, minutes: f64) -> f64 {
            let yaw = |q: DQuat| q.to_euler(glam::EulerRot::ZYX).0.to_degrees();
            let (from, mut off, mut before) = (self.t, 0.0, None::<f64>);
            while self.t - from < minutes * 60.0 {
                let t = self.t - from;
                let want = [22.0 * (t * 0.13).sin() + 6.0 * (t * 0.5).sin(), 8.0 + 2.0 * (t * 0.09).sin(), 0.0];
                self.step(want, 25.0);
                let error = yaw(self.tracker.orientation()) - yaw(self.q);
                if let Some(was) = before {
                    off += (error - was + 180.0f64).rem_euclid(360.0) - 180.0;
                }
                if t > 20.0 {
                    before = Some(error);
                }
            }
            off
        }
    }

    fn swapped() -> HardIron {
        HardIron { axes: [(1, 1.0), (0, -1.0), (2, 1.0)], offset: DVec3::new(0.17, -0.13, 0.12) }
    }

    #[test]
    fn six_movements_settle_every_arrangement() {
        for (i, arrangement) in arrangements(None).into_iter().enumerate() {
            let turn = i as f64;
            let offset = DVec3::new(turn.sin(), (turn * 2.3).cos(), (turn * 1.7).sin()) * 0.17;
            let mut head = Head::new(HardIron { offset, ..arrangement }, 0.15, Room::default());
            let (state, took) = head.measured();
            let CompassState::Measured { fit } = state else {
                panic!("{}: {state:?}", arrangement.axes_summary());
            };
            let off = head.heading_error(fit);
            assert_eq!(fit.axes, arrangement.axes);
            assert!(off < 3.0, "{}: {off:.1} deg of heading", arrangement.axes_summary());
            assert!(took < 30.0, "{took:.0} s is not a short one");
            assert_eq!(head.tracker.hard_iron(), Some(fit), "and it is in use");
        }
    }

    /// The whole of it: the head whose ordinary wear never settles the magnetometer, and the room
    /// that turns because of it.
    #[test]
    fn a_room_that_turned_stays_where_it_is() {
        for stale in [0.1, 0.2, -0.2] {
            let mut never = Head::new(swapped(), stale, Room { slope: 0.1, ..Room::default() });
            let before = never.desk(15.0);
            assert!(never.tracker.hard_iron().is_none(), "wear alone settled it: {:?}", never.tracker.magnetic_status().fit);
            assert!(!matches!(never.tracker.magnetic_status().fit, FitState::Fitted { .. }));
            assert!(never.tracker.compass_wanted(), "and nobody was told what to do about it");

            let mut asked = Head::new(swapped(), stale, Room { slope: 0.1, ..Room::default() });
            let (state, took) = asked.measured();
            assert!(matches!(state, CompassState::Measured { .. }), "{state:?}");
            asked.tracker.stop_compass();
            let after = asked.desk(15.0);
            println!("bias {stale:+.2} deg/s out: {before:+.1} deg in 15 minutes before, {after:+.1} after {took:.0} s of movements");
            assert!(before.abs() > 45.0, "the room did not turn: {before:.1}");
            assert!(after.abs() < 4.0, "the room still turned: {after:.1}");
            assert!(!asked.tracker.compass_wanted());
        }
    }

    /// Sits and works, as the buddy did on 2026-12-26: a degree or two about one way of facing,
    /// a glance aside every minute and a half. Returns how far yaw went off after `settled`
    /// seconds, at most, and how far it was off just before, both in degrees.
    fn sit(head: &mut Head, minutes: f64, settled: f64) -> (f64, f64) {
        let yaw = |q: DQuat| q.to_euler(glam::EulerRot::ZYX).0.to_degrees();
        let (from, mut worst, mut at) = (head.t, 0.0f64, None::<f64>);
        while head.t - from < minutes * 60.0 {
            let t = head.t - from;
            let aside = if t % 90.0 > 84.0 { 14.0 } else { 0.0 };
            head.step([1.5 * (t * 0.11).sin() + aside, 30.0 + 0.8 * (t * 0.07).sin(), 4.0], 25.0);
            if t >= settled {
                let off = yaw(head.tracker.orientation()) - yaw(head.q);
                worst = worst.max((off - *at.get_or_insert(off)).abs());
            }
        }
        (worst, at.unwrap_or(0.0))
    }

    /// His glasses: the strong magnet, and the layout out of the device table.
    fn his(stale: f64) -> Head {
        let truth = HardIron { offset: DVec3::new(1.68, 2.63, -4.92), ..swapped() };
        let mut head = Head::new(truth, stale, Room { slope: 0.05, ..Room::default() });
        head.tracker.set_magnetometer_layout(Some(truth.axes));
        head
    }

    #[test]
    fn a_buddy_who_sits_and_works_has_a_room_that_stays() {
        for stale in [0.05, -0.05, 0.15] {
            let mut head = his(stale);
            let (worst, before) = sit(&mut head, 20.0, 150.0);
            println!("bias {stale:+.2} out: {before:+.1} deg by the time it held, {worst:.1} more in 20 minutes");
            let status = head.tracker.magnetic_status();
            let FitState::Fitted { firm, .. } = status.fit else { panic!("{:?}", status.fit) };
            assert!(!firm && head.tracker.firm_hard_iron().is_none(), "this is not one to remember");
            assert!(status.accepted);
            assert!(worst < 4.0, "the room still turned: {worst:.1}");
            assert!(!head.tracker.compass_wanted());
        }
    }

    /// The glasses slip a little on the nose, or their field comes to be known better: the anchor
    /// finds itself three degrees out at once. It takes that for what it is, not for a gyro that
    /// drifts, or the view is turned on past the mark and back: by 6.8 degrees in half a minute on the
    /// buddy's head, 2026-12-27, just after he had recentred.
    #[test]
    fn an_error_that_comes_at_once_does_not_set_the_view_turning() {
        let yaw = |q: DQuat| q.to_euler(glam::EulerRot::ZYX).0.to_degrees();
        for step in [3.0, -3.0, 6.0] {
            let mut head = his(0.03);
            sit(&mut head, 6.0, 0.0);
            let off = |h: &Head| yaw(h.tracker.orientation()) - yaw(h.q);
            let before = off(&head);
            let slipped = DQuat::from_rotation_z(f64::to_radians(step)) * FIELD - FIELD;
            head.truth.offset += head.q.inverse() * slipped;
            let (from, mut most, mut least, mut trim) = (head.t, 0.0f64, 0.0f64, 0.0f64);
            while head.t - from < 180.0 {
                let t = head.t - from;
                // At work: turns by which the anchor may hide its own.
                head.step([10.0 * (t * 0.9).sin(), 30.0 + 3.0 * (t * 0.7).sin(), 4.0], 25.0);
                let now = (off(&head) - before) * -step.signum();
                (most, least) = (most.max(now), least.min(now));
                trim = trim.max((head.tracker.mag_trim().length() - 0.03).abs());
            }
            println!("{step:+.0} deg at once: turned by {most:.1} and {least:.1}, the gyro's zero {trim:.3} deg/s out");
            assert!(most < step.abs() + 0.7, "it ran past the mark: {most:.1} deg for {step:.0}");
            assert!(trim < 0.1, "taken for a drift of {trim:.2} deg/s");
        }
    }

    /// The buddy recentres with the anchor some degrees out, or paused while the room turned: what they
    /// face is forward now, and the anchor holds that and not where the room was before.
    #[test]
    fn a_recentre_leaves_the_anchor_nothing_to_put_right() {
        let yaw = |q: DQuat| q.to_euler(glam::EulerRot::ZYX).0.to_degrees();
        let work = |head: &mut Head, seconds: f64| {
            let until = head.t + seconds;
            while head.t < until {
                let t = head.t;
                head.step([10.0 * (t * 0.9).sin(), 30.0 + 3.0 * (t * 0.7).sin(), 4.0], 25.0);
            }
        };
        for (step, paused) in [(4.0, false), (-4.0, false), (0.0, true)] {
            let mut head = his(0.1);
            sit(&mut head, 6.0, 0.0);
            let off = |h: &Head| yaw(h.tracker.orientation()) - yaw(h.q);
            if paused {
                // Nothing to steer by, and the room turns.
                head.room.no_magnetometer = true;
                work(&mut head, 200.0);
                assert!(!head.tracker.magnetic_status().accepted);
            } else {
                let slipped = DQuat::from_rotation_z(f64::to_radians(step)) * FIELD - FIELD;
                head.truth.offset += head.q.inverse() * slipped;
                work(&mut head, 5.0);
            }
            head.tracker.recenter();
            head.room.no_magnetometer = false;
            let (at, from, mut worst) = (off(&head), head.t, 0.0f64);
            while head.t - from < 60.0 {
                work(&mut head, 0.5);
                worst = worst.max((off(&head) - at).abs());
            }
            println!("{step:+.0} deg out, paused {paused}: the view moved by {worst:.1} deg after the recentre");
            assert!(worst < 1.6, "it moved by {worst:.1} deg");
            assert!(head.tracker.magnetic_status().holding());
        }
    }

    /// A head that turns slowly for minutes is not a gyro that drifts: the compass turns with it.
    #[test]
    fn a_slow_turn_of_the_head_is_not_learned_as_drift() {
        let yaw = |q: DQuat| q.to_euler(glam::EulerRot::ZYX).0.to_degrees();
        for rate in [0.1, -0.1, 0.25] {
            let mut head = his(0.0);
            sit(&mut head, 4.0, 0.0);
            let off = |h: &Head| yaw(h.tracker.orientation()) - yaw(h.q);
            let (before, from, mut worst, mut trim) = (off(&head), head.t, 0.0f64, 0.0f64);
            while head.t - from < 300.0 {
                let t = head.t - from;
                head.step([rate * t + 1.5 * (t * 0.11).sin(), 30.0 + 0.8 * (t * 0.07).sin(), 4.0], 25.0);
                worst = worst.max((off(&head) - before).abs());
                trim = trim.max(head.tracker.mag_trim().length());
            }
            println!("turning by {rate:+.2} deg/s: {trim:.3} deg/s learned, the view {worst:.1} deg out");
            assert!(trim < 0.02, "{trim:.3} of {rate:.2} deg/s learned as drift");
            assert!(worst < 2.0, "{worst:.1}");
        }
    }

    /// What was learned facing one way is not trusted the other: looking there turns nothing.
    #[test]
    fn looking_far_aside_after_sitting_still_does_not_swing_the_room() {
        let yaw = |q: DQuat| q.to_euler(glam::EulerRot::ZYX).0.to_degrees();
        for want in [[70.0, 30.0, 0.0], [-70.0, 0.0, 0.0], [0.0, -30.0, 0.0], [170.0, 10.0, 0.0]] {
            let mut head = his(0.05);
            sit(&mut head, 5.0, 0.0);
            let off = |h: &Head| (yaw(h.tracker.orientation()) - yaw(h.q) + 180.0).rem_euclid(360.0) - 180.0;
            let (before, mut worst) = (off(&head), 0.0f64);
            for _ in 0..90_000 {
                head.step(want, 60.0);
                worst = worst.max((off(&head) - before).abs());
            }
            println!("looking to {want:?}: {worst:.1} deg");
            assert!(worst < 6.0, "{want:?}: it swung by {worst:.1} deg");
        }
    }

    /// Known firmly, and then the magnet changes and the buddy only sits.
    #[test]
    fn sitting_replaces_a_firm_offset_only_when_the_glasses_changed() {
        let mut head = his(0.0);
        let until = 300.0;
        while head.t < until {
            let t = head.t;
            head.step([45.0 * (t * 0.3).sin(), 20.0 * (t * 0.23).sin(), 12.0 * (t * 0.37).sin()], 40.0);
        }
        let firm = head.tracker.firm_hard_iron().expect("a firm one");
        let mut again = his(0.05);
        again.tracker.set_hard_iron(Some(firm));
        sit(&mut again, 15.0, 0.0);
        assert_eq!(again.tracker.firm_hard_iron(), Some(firm), "sitting still knew better");

        let mut changed = his(0.05);
        changed.truth.offset += DVec3::new(0.3, -0.3, 0.2);
        changed.tracker.set_hard_iron(Some(firm));
        let (worst, _) = sit(&mut changed, 20.0, 400.0);
        println!("changed: {worst:.1} deg");
        assert!(changed.tracker.hard_iron() != Some(firm));
        assert!(worst < 5.0, "{worst:.1}");
    }

    /// 14:27 on 2026-12-26: the glasses turned about in the hands, where their magnets read half a
    /// gauss otherwise, then worn again a little differently. That fit was taken, and the room
    /// was swung by tens of degrees.
    #[test]
    fn glasses_turned_about_in_the_hands_do_not_teach_it_a_wrong_field() {
        for before in [0.5, 6.0] {
            let mut head = his(0.05);
            sit(&mut head, before, 0.0);
            let worn = head.truth.offset;
            let until = head.t + 27.0;
            while head.t < until {
                let t = head.t;
                // In a hand the temples close and open again.
                head.truth.offset = worn + DVec3::new(0.05, -0.5, 0.2) * (0.6 + 0.4 * (t * 0.9).sin());
                head.step([170.0 * (t * 0.8).sin(), 80.0 * (t * 0.7).sin(), 170.0 * (t * 0.5).sin()], 300.0);
            }
            head.truth.offset = worn + DVec3::new(0.05, -0.05, 0.03);
            let (worst, _) = sit(&mut head, 15.0, 170.0);
            let fit = head.tracker.hard_iron().expect("found again");
            let wrong = head.heading_error(fit);
            println!("handled after {before} min: {worst:.1} deg in 15 minutes, {wrong:.0} at the far sides");
            assert!(head.tracker.magnetic_status().accepted);
            assert!(worst < 4.0, "{worst:.1}");
        }
    }

    /// Worn, taken off and laid on the table, as on the Mac on 2026-12-26: the view went on turning by
    /// 9 degrees a minute, by a correction nothing could check any more, and it was called holding.
    #[test]
    fn laid_on_the_table_the_view_does_not_turn_by_itself() {
        let yaw = |q: DQuat| q.to_euler(glam::EulerRot::ZYX).0.to_degrees();
        for (stale, own) in [(0.05, DVec3::new(0.05, -0.05, 0.03)), (-0.15, DVec3::new(-0.06, 0.06, 0.05)), (0.2, DVec3::new(0.0, 0.09, -0.03))] {
            let mut head = his(stale);
            sit(&mut head, 6.0, 0.0);
            let worn = head.truth.offset;
            let until = head.t + 25.0;
            while head.t < until {
                let t = head.t;
                head.truth.offset = worn + DVec3::new(0.05, -0.5, 0.2) * (0.6 + 0.4 * (t * 0.9).sin());
                head.step([170.0 * (t * 0.8).sin(), 80.0 * (t * 0.7).sin(), 170.0 * (t * 0.5).sin()], 300.0);
            }
            // Where they lie, what is left once the old offset is out has little of it level.
            let lying = DQuat::from_rotation_z(20f64.to_radians()) * DQuat::from_rotation_y(10f64.to_radians());
            let level = DVec3::new(FIELD.x, FIELD.y, 0.0);
            let lies = worn + own - lying.inverse() * level * 0.85;
            head.truth.offset = lies;
            head.table = true;
            let from = head.t;
            let (mut start, mut worst) = (None, 0.0f64);
            while head.t - from < 420.0 {
                let t = head.t - from;
                // Something beside them is moved, for a moment.
                let nudge = if (45.0..60.0).contains(&t) { DVec3::new(-0.01, 0.03, 0.0) } else { DVec3::ZERO };
                head.truth.offset = lies + nudge;
                head.step([20.0, 10.0, 0.0], 60.0);
                let off = (yaw(head.tracker.orientation()) - yaw(head.q) + 180.0).rem_euclid(360.0) - 180.0;
                if t >= 30.0 {
                    worst = worst.max((off - *start.get_or_insert(off)).abs());
                }
            }
            println!("on the table: {worst:.1} deg in 6.5 minutes");
            assert!(worst < 1.5, "it turned by {worst:.1} deg on the table");
        }
    }

    /// What is shown by the clock is what the anchor does: each of these stayed or flickered "holding".
    #[test]
    fn it_does_not_say_it_holds_when_it_does_not() {
        let still = |head: &mut Head, seconds: f64| {
            let (until, mut changes, mut last) = (head.t + seconds, 0, head.tracker.magnetic_status().holding());
            while head.t < until {
                head.step([0.0, 30.0, 0.0], 25.0);
                let now = head.tracker.magnetic_status().holding();
                changes += (now != last) as u32;
                last = now;
            }
            (changes, last)
        };
        let known = |fit| {
            let mut head = Head::new(swapped(), 0.0, Room::default());
            head.tracker.set_measured_hard_iron(fit);
            head
        };
        // Empty readings and all, it holds without a flicker.
        let mut head = known(swapped());
        assert_eq!(still(&mut head, 40.0), (1, true));
        // The readings stop.
        head.room.no_magnetometer = true;
        assert_eq!(still(&mut head, 10.0), (1, false), "a magnetometer that stopped");
        head.room.no_magnetometer = false;
        assert_eq!(still(&mut head, 10.0), (1, true));

        // The field turns by 40 degrees, as strong as before: nothing is put right by it.
        let mut head = known(swapped());
        still(&mut head, 40.0);
        let level = FIELD.truncate().length();
        head.truth.offset += head.q.inverse()
            * (DQuat::from_rotation_z(40f64.to_radians()) * FIELD - FIELD);
        let (changes, last) = still(&mut head, 12.0);
        assert!(!last && changes == 1, "{changes} {last}, field {level:.2}");

        // Right at the edge of the strength let through, where the noise decides.
        let mut head = known(swapped());
        still(&mut head, 40.0);
        head.truth.offset += head.q.inverse() * FIELD * 0.15;
        let (changes, _) = still(&mut head, 25.0);
        assert!(changes <= 1, "it flickered {changes} times");
    }

    #[test]
    fn beside_a_magnet_it_is_refused_or_right() {
        let mut refused = 0;
        for strength in [0.02, 0.05, 0.1, 0.2, 0.4] {
            let old = HardIron { offset: DVec3::splat(0.05), ..HardIron::NONE };
            let mut head = Head::new(swapped(), 0.1, Room { magnet: strength, ..Room::default() });
            head.tracker.set_hard_iron(Some(old));
            match head.measured().0 {
                CompassState::Measured { fit } => {
                    head.room.magnet = 0.0;
                    let off = head.heading_error(fit);
                    println!("magnet {strength} G: taken, {off:.1} deg of heading away from it");
                    assert_eq!(fit.axes, swapped().axes);
                    assert!(off < 15.0, "{strength} G: {off:.1} deg");
                }
                state => {
                    println!("magnet {strength} G: {state:?}");
                    assert!(matches!(state, CompassState::Unclear(_)));
                    assert_eq!(head.tracker.hard_iron(), Some(old), "refused, and still changed something");
                    assert!(!head.tracker.hard_iron_on_purpose());
                    refused += 1;
                }
            }
        }
        assert!(refused > 0, "a magnet as strong as Earth was believed");
    }

    /// The buddy's glasses on 2026-12-26: 5.8 G in every reading, and a field remembered from
    /// before they came by it.
    #[test]
    fn glasses_with_a_strong_magnet_in_them_are_measured_like_any_other() {
        let truth = HardIron { offset: DVec3::new(-2.76, 1.64, -4.83), ..swapped() };
        let mut head = Head::new(truth, 0.1, Room::default());
        head.tracker.set_measured_hard_iron(HardIron { offset: DVec3::new(0.28, -0.30, 0.0), ..swapped() });
        // What is remembered is dropped, not steered by.
        for _ in 0..40_000 {
            head.step([0.0; 3], 25.0);
        }
        assert_eq!(head.tracker.hard_iron(), None);
        assert!(!head.tracker.hard_iron_on_purpose());
        assert!(head.tracker.has_magnetometer());
        let CompassState::Measured { fit } = head.measured().0 else {
            panic!("refused: {:?}", head.tracker.compass());
        };
        assert_eq!(fit.axes, truth.axes);
        assert!((fit.offset - truth.offset).length() < 0.03, "{:?}", fit.offset);
    }

    /// With the layout known, a magnet beside the head still may not make it steer wrong.
    #[test]
    fn with_the_layout_known_beside_a_magnet_it_is_refused_or_right_enough() {
        let mut measured = 0;
        for magnet in [0.0, 0.02, 0.05, 0.1, 0.2, 0.45] {
            let truth = swapped();
            let mut head = Head::new(truth, 0.1, Room { magnet, ..Room::default() });
            head.tracker.set_magnetometer_layout(Some(truth.axes));
            if let CompassState::Measured { fit } = head.measured().0 {
                measured += 1;
                assert_eq!(fit.axes, truth.axes);
                let wrong = ((fit.offset - truth.offset).length() / FIELD.truncate().length()).to_degrees();
                assert!(wrong < 8.0, "{wrong:.0} deg wrong beside {magnet} G");
            }
        }
        assert!(measured > 0);
    }

    #[test]
    fn it_ends_by_itself_when_nothing_comes_of_it() {
        let mut head = Head::new(swapped(), 0.1, Room { no_magnetometer: true, ..Room::default() });
        assert_eq!(head.measured().0, CompassState::Unclear(Unclear::NoReadings));
        assert!(!head.tracker.has_magnetometer());

        let mut head = Head::new(swapped(), 0.1, Room::default());
        head.tracker.start_compass();
        for _ in 0..21_000 {
            head.step([0.0; 3], 25.0);
        }
        assert_eq!(head.tracker.compass(), Some(CompassState::Unclear(Unclear::TooLong)));
        assert_eq!(head.tracker.hard_iron(), None);
    }

    #[test]
    fn put_away_half_way_it_changes_nothing() {
        let mut head = Head::new(swapped(), 0.1, Room::default());
        let old = HardIron { offset: DVec3::splat(0.05), ..HardIron::NONE };
        head.tracker.set_hard_iron(Some(old));
        head.tracker.start_compass();
        for _ in 0..5000 {
            head.step([40.0, 0.0, 0.0], 25.0);
        }
        assert!(matches!(head.tracker.compass(), Some(CompassState::Asking { ask: Ask::Right, step: 2, .. })));
        head.tracker.stop_compass();
        assert_eq!(head.tracker.compass(), None);
        assert_eq!(head.tracker.hard_iron(), Some(old));
    }

    #[test]
    fn wear_does_not_replace_what_was_measured_unless_the_glasses_changed() {
        let look = |head: &mut Head, minutes: f64| {
            let until = head.t + minutes * 60.0;
            while head.t < until {
                let t = head.t;
                head.step([45.0 * (t * 0.3).sin(), 20.0 * (t * 0.23).sin(), 12.0 * (t * 0.37).sin()], 40.0);
            }
        };
        let mut head = Head::new(swapped(), 0.0, Room::default());
        let CompassState::Measured { fit } = head.measured().0 else { panic!() };
        look(&mut head, 5.0);
        assert!(matches!(head.tracker.magnetic_status().fit, FitState::Fitted { .. }));
        assert_eq!(head.tracker.hard_iron(), Some(fit));
        // A magnetic clip-on goes on.
        head.truth.offset += DVec3::new(0.0, 0.15, -0.1);
        look(&mut head, 26.0);
        let now = head.tracker.hard_iron().expect("an offset");
        assert!((now.offset - head.truth.offset).length() < 0.02, "{now:?}");
        assert!(!head.tracker.hard_iron_on_purpose());
    }
}
