//! The magnetometer's own offset, measured while the glasses are worn.
//!
//! A magnetometer in a pair of glasses reads Earth's field plus the field of everything bolted
//! to it — the speaker magnets above all. That second part turns with the head, so it is a
//! constant in the *head* frame (a "hard-iron" offset), and on XREAL glasses it is bigger than
//! Earth's field: HoloFrame fitted about 0.25 G against a true field of about 0.16 G. Left in,
//! the apparent heading bends by tens of degrees depending on where you face, and a magnetic
//! anchor then steers yaw toward a heading that is simply wrong — measured at 23–32 degrees on a
//! head that had not drifted. So the anchor must not run until this offset is known.
//!
//! ## How it is fitted
//!
//! Over a short window the gyro's orientation `R` is good to a fraction of a degree, and the
//! field in the world `F` is constant, so every sample says
//!
//! ```text
//!     R · (P·m − c) = F
//! ```
//!
//! with `m` the raw reading, `c` the offset and `P` how the magnetometer's axes sit relative to
//! the gyro's. For a fixed `P` that is linear in `c` and `F`, and eliminating `F` leaves a 3×3
//! system for `c` alone, built from running sums. Each window gets its own `F`, so slow yaw drift
//! between windows costs nothing: only the rotation *within* a window is trusted.
//!
//! `P` is not assumed. The magnetometer is a separate chip and nothing says its axes are the
//! gyro's; one axis swapped or flipped makes every fit wrong in a way no offset can repair. The
//! sums are kept in a form that lets every signed axis permutation be tried at solve time, and
//! the one that explains the data is kept — clearly better than the rest, or not at all.
//!
//! ## What it needs from the buddy
//!
//! Nothing deliberate, but some variety. Turning only left and right leaves the offset along
//! the vertical unmeasured. Where nothing says how the magnetometer sits, the fit waits until the
//! head has also looked up and down; until it is satisfied it says why, and the anchor stays off.
//!
//! Where the device table says how it sits ([`layout`]) it does not wait for that. A buddy who
//! sat and worked on 2026-12-26 turned his head by two degrees for minutes on end, never far
//! enough up and down in twenty minutes, and the room turned all the while. Yet movements that
//! small, enough of them, do say where the field points -- for a head that goes on facing much
//! the same way. So the answer is taken as soon as it is good for *something*, together with how
//! far wrong it can be ([`FitState::Fitted`]'s `doubt`), and the anchor corrects only what is
//! past that doubt where the head is now facing.

use std::collections::VecDeque;

use glam::{DMat3, DQuat, DVec3};

use crate::AxisMap;

/// One sample every this many seconds. The field changes slowly; 50 Hz is plenty and keeps
/// the sums from being dominated by any one still moment.
const SAMPLE_EVERY_S: f64 = 0.02;
/// A window is this long. Short enough that the gyro alone holds orientation to well under a
/// degree across it, long enough to contain some head movement.
const WINDOW_S: f64 = 20.0;
/// Windows remembered: twenty minutes. Old enough ones fall out, so a fit follows a change.
const WINDOWS: usize = 60;
/// Samples taken while the head turns faster than this are skipped: the magnetometer and the
/// gyro are not sampled at exactly the same instant, and mid-flick that skew is an error.
pub(crate) const MAX_RATE_DPS: f64 = 90.0;
/// A reading with an axis this strong, in gauss, is the sensor's rail and not a field: the XREAL Air
/// sends (−16, −16, −16) now and then, an empty reading.
const RAIL_GAUSS: f64 = 15.9;
/// Earth's field, with room for what a building does to it. What is left of a reading once the
/// glasses' own field is out has to be in here, or that own field is no longer what it was.
pub(crate) const FIELD_GAUSS: std::ops::RangeInclusive<f64> = 0.05..=1.0;

/// Whether a raw reading is a field at all.
///
/// How strong it is says nothing: the glasses' own magnets are a constant in the head's frame and
/// come out in the fit whatever their size. Until 2026-12-26 anything over 2 G was a glitch, and a
/// pair of glasses that had come to read 5.8 G all the time (0.3 to 0.4 in September: something
/// magnetic had got to them) had every reading thrown away without a word, and their room turned.
pub(crate) fn plausible(raw: DVec3) -> bool {
    raw.length() > 0.02 && raw.abs().max_element() < RAIL_GAUSS
}

/// At least a minute of samples before any answer.
const MIN_SAMPLES: f64 = 3000.0;
/// How much the head must have turned about its least-turned axis, within windows. 0 means
/// never, 1 means every direction equally. Only turning left and right gives 0; glancing up
/// and down by fifteen degrees or so now and then, as at a desk, gives about 0.01.
const MIN_COVERAGE: f64 = 0.006;
/// How far wrong one 50 Hz reading can be, in gauss, for the doubt of a fit. Ten times the
/// sensor's noise: what is wrong with a reading is mostly the same a moment later (the field bent
/// a little by the glasses, the gyro's own error), so a second of them is worth far fewer than
/// fifty. With this the fits of the first minutes of three recordings lay within about 1.5 times
/// their doubt of what the whole recording gave.
const DOUBT_GAUSS: f64 = 0.07;
/// What Earth's field may be along any axis before anything is known, in gauss.
const EARTH_GAUSS: f64 = 0.3;
/// A fit whose doubt is more than the whole of the field's horizontal part cannot tell which way
/// the field points: not yet of use. Below that it is, because the anchor puts right only what is
/// past the doubt. Tried at 0.4, 0.7 and 1 on three recordings: at 1 the anchor starts after 70 to
/// 90 seconds in all of them, a buddy sitting still included, and holds as well or better.
pub(crate) const MAX_DOUBT_SHARE: f64 = 1.0;
/// The most a worn head's window leaves unexplained by the best offset for that window alone, in
/// gauss. What the glasses' magnets do at the sensor is not the same in a hand as on a head -- by up
/// to half a gauss on the buddy's, 2026-12-26 -- so a window in which they are picked up, turned over
/// or taken off fits nothing: 0.10 to 0.27 G over, in two recordings, where nothing worn in three
/// went past 0.036, a head shaken at 500 deg/s included. The glasses' own wear sensor does not do:
/// it said "worn" in the hands.
const HANDLED_GAUSS: f64 = 0.06;
/// The field that is left must be steady to within this share of its own size.
const MAX_RESIDUAL_SHARE: f64 = 0.15;
/// ...and the best axis arrangement must beat the next best by this factor.
const DECISIVE: f64 = 0.6;

/// How a magnetometer's axes map onto the gyro's: [`HardIron::axes`].
pub type Layout = [(usize, f64); 3];

/// The layout of glasses whose device table says how both chips sit in them.
pub fn layout(imu: &AxisMap, magnetometer: spatiand_hmd::device::Mounting) -> Option<Layout> {
    // Where each raw axis lands: in the tracker's frame, as a reading does, and in truth.
    let raw = [DVec3::X, DVec3::Y, DVec3::Z];
    let lands = raw.map(|v| imu.apply(v));
    let truly = magnetometer.map(crate::axis::unit);
    let mut rows = [(3, 0.0); 3];
    for (from, to) in lands.iter().zip(&truly) {
        let one = |v: &DVec3| (0..3).find(|i| v[*i].abs() > 0.5).map(|i| (i, v[i].signum()));
        let ((a, sa), (b, sb)) = (one(from)?, one(to)?);
        rows[b] = (a, sa * sb);
    }
    if rows.iter().any(|r| r.0 == 3) {
        return None;
    }
    // As `arrangements` has them: of a layout and its negative, the one whose first is positive.
    let first = rows[0].1;
    Some(rows.map(|(axis, sign)| (axis, sign * first)))
}

/// A fitted offset and how the magnetometer's axes map onto the gyro's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HardIron {
    /// Row `i` names which raw axis becomes axis `i`, and with which sign: `(axis, sign)`.
    pub axes: [(usize, f64); 3],
    /// Gauss, in the gyro's frame, after `axes` is applied.
    pub offset: DVec3,
}

impl HardIron {
    /// Nothing moved and nothing subtracted. Not a measurement; what the anchor did before.
    pub const NONE: HardIron = HardIron {
        axes: [(0, 1.0), (1, 1.0), (2, 1.0)],
        offset: DVec3::ZERO,
    };

    /// The raw reading in the gyro's frame, with the glasses' own field taken out.
    pub fn apply(&self, raw: DVec3) -> DVec3 {
        self.arrange(raw) - self.offset
    }

    /// The raw reading in the gyro's frame, the glasses' own field still in it.
    pub(crate) fn arrange(&self, raw: DVec3) -> DVec3 {
        DVec3::new(
            raw[self.axes[0].0] * self.axes[0].1,
            raw[self.axes[1].0] * self.axes[1].1,
            raw[self.axes[2].0] * self.axes[2].1,
        )
    }

    fn matrix(&self) -> DMat3 {
        let mut cols = [DVec3::ZERO; 3];
        for (row, (axis, sign)) in self.axes.iter().enumerate() {
            cols[*axis][row] = *sign;
        }
        DMat3::from_cols(cols[0], cols[1], cols[2])
    }

    /// `"x+ y+ z+"`, for the log.
    pub fn axes_summary(&self) -> String {
        self.axes
            .iter()
            .map(|(a, s)| format!("{}{}", ["x", "y", "z"][*a], if *s > 0.0 { "+" } else { "-" }))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// How the fit stands, for the log.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FitState {
    /// Not enough samples yet.
    Gathering { seconds: f64 },
    /// Enough samples but not enough variety: the head has not looked around enough.
    NarrowView { coverage: f64 },
    /// Plenty of everything, and no arrangement explains the readings. Something in the room
    /// is changing the field, or the magnetometer is not what this assumes.
    NoFit { residual_share: f64 },
    /// Two arrangements explain it about equally.
    Undecided,
    Fitted {
        fit: HardIron,
        /// Earth's field as measured here, gauss.
        field: f64,
        residual_share: f64,
        coverage: f64,
        /// How far wrong the offset can be: its covariance, in gauss squared, in the gyro's frame.
        doubt: DMat3,
        /// Whether the head has looked round enough for the offset to be right whichever way it
        /// faces, and so worth remembering for another day.
        firm: bool,
    },
}

#[derive(Debug, Clone, Copy)]
struct Window {
    n: f64,
    /// Σ R
    sum_r: DMat3,
    /// Σ R[a][i]·m[j], so that Σ R·P·m can be formed for any P afterwards.
    t: [[[f64; 3]; 3]; 3],
    sum_m: DVec3,
    sum_mm: f64,
}

// Written out, not derived: glam's `DMat3::default()` is the identity, not zero, and a sum
// that starts at the identity biased every fit by a hundredth of a gauss.
impl Default for Window {
    fn default() -> Self {
        Window {
            n: 0.0,
            sum_r: DMat3::ZERO,
            t: [[[0.0; 3]; 3]; 3],
            sum_m: DVec3::ZERO,
            sum_mm: 0.0,
        }
    }
}

impl Window {
    fn add(&mut self, r: DMat3, m: DVec3) {
        self.n += 1.0;
        self.sum_r += r;
        for a in 0..3 {
            for i in 0..3 {
                let rai = r.col(i)[a];
                for j in 0..3 {
                    self.t[a][i][j] += rai * m[j];
                }
            }
        }
        self.sum_m += m;
        self.sum_mm += m.length_squared();
    }

    /// Σ R·P·m and Σ P·m for this arrangement.
    fn sums(&self, p: DMat3) -> (DVec3, DVec3) {
        let mut rm = DVec3::ZERO;
        for a in 0..3 {
            let mut v = 0.0;
            for i in 0..3 {
                for j in 0..3 {
                    let pij = p.col(j)[i];
                    if pij != 0.0 {
                        v += pij * self.t[a][i][j];
                    }
                }
            }
            rm[a] = v;
        }
        (rm, p * self.sum_m)
    }
}

/// Every signed permutation of three axes that could be told apart: 6 orders × 4 sign patterns.
///
/// Not 8. An arrangement and its exact negative explain any reading equally well — the field
/// simply comes out pointing the other way, with the offset negated — so nothing can tell
/// them apart. Nothing needs to: the anchor compares headings, and both turn together. So the
/// first axis always keeps its sign.
pub(crate) fn arrangements(known: Option<Layout>) -> Vec<HardIron> {
    if let Some(axes) = known {
        return vec![HardIron { axes, offset: DVec3::ZERO }];
    }
    const ORDERS: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let mut out = Vec::with_capacity(24);
    for order in ORDERS {
        for signs in (0..8).step_by(2) {
            let sign = |bit: usize| if signs & (1 << bit) == 0 { 1.0 } else { -1.0 };
            out.push(HardIron {
                axes: [(order[0], sign(0)), (order[1], sign(1)), (order[2], sign(2))],
                offset: DVec3::ZERO,
            });
        }
    }
    out
}

pub struct HardIronFit {
    windows: VecDeque<Window>,
    current: Window,
    window_age: f64,
    since_sample: f64,
    state: FitState,
    arrangements: Vec<HardIron>,
    handled: bool,
}

impl Default for HardIronFit {
    fn default() -> Self {
        Self::new()
    }
}

impl HardIronFit {
    pub fn new() -> Self {
        Self::knowing(None)
    }

    /// With the layout known from the device table, only the offset is left to find.
    pub fn knowing(layout: Option<Layout>) -> Self {
        Self {
            windows: VecDeque::new(),
            current: Window::default(),
            window_age: 0.0,
            since_sample: 0.0,
            state: FitState::Gathering { seconds: 0.0 },
            arrangements: arrangements(layout),
            handled: false,
        }
    }

    pub fn state(&self) -> FitState {
        self.state
    }

    /// Whether the glasses are being handled, not worn: true from the window that shows it until
    /// one has passed that does not. Only told where the axes are known.
    pub fn handled(&self) -> bool {
        self.handled
    }

    /// What the best offset for this window alone leaves of its readings, in gauss.
    fn left_over(&self, w: &Window) -> Option<f64> {
        let [only] = self.arrangements[..] else { return None };
        let (rm, m) = w.sums(only.matrix());
        let prior = (DOUBT_GAUSS / EARTH_GAUSS).powi(2);
        let info = DMat3::IDENTITY * (w.n + prior) - w.sum_r.transpose() * w.sum_r / w.n;
        let c = invert(&info)? * (m - w.sum_r.transpose() * rm / w.n + m * (prior / w.n));
        let f = (rm - w.sum_r * c) / w.n;
        let squares =
            w.sum_mm - 2.0 * c.dot(m) + w.n * c.length_squared() - w.n * f.length_squared();
        Some((squares.max(0.0) / w.n).sqrt())
    }

    /// Feed one IMU sample: the orientation the gyro believes, how fast the head is turning,
    /// and the raw magnetometer reading in the gyro's canonical frame. Returns true when a
    /// window closed and the state may have changed.
    pub fn feed(&mut self, q: DQuat, rate_dps: f64, raw_mag: DVec3, dt: f64) -> bool {
        self.window_age += dt;
        self.since_sample += dt;
        if self.since_sample >= SAMPLE_EVERY_S {
            self.since_sample = 0.0;
            // One empty reading outweighs a window's worth of real ones in a least-squares fit.
            if rate_dps < MAX_RATE_DPS && plausible(raw_mag) {
                self.current.add(DMat3::from_quat(q), raw_mag);
            }
        }
        if self.window_age < WINDOW_S {
            return false;
        }
        self.window_age = 0.0;
        let closed = std::mem::take(&mut self.current);
        if closed.n >= 10.0 {
            let was = self.handled;
            self.handled = self.left_over(&closed).is_some_and(|g| g > HANDLED_GAUSS);
            if self.handled {
                // They will not sit as they did, so nothing from before is about them now.
                self.windows.clear();
            }
            if self.handled || was {
                // The window after may have the end of it in it.
                self.state = FitState::Gathering { seconds: 0.0 };
                return true;
            }
            self.windows.push_back(closed);
            while self.windows.len() > WINDOWS {
                self.windows.pop_front();
            }
        }
        self.state = self.solve();
        true
    }

    fn solve(&self) -> FitState {
        let total: f64 = self.windows.iter().map(|w| w.n).sum();
        if total < MIN_SAMPLES {
            return FitState::Gathering {
                seconds: total * SAMPLE_EVERY_S,
            };
        }
        // How much the head has turned is the same whatever the arrangement.
        let mut info = DMat3::ZERO;
        for w in &self.windows {
            info += DMat3::IDENTITY * w.n - w.sum_r.transpose() * w.sum_r / w.n;
        }
        let coverage = min_eigenvalue(&info) / total;
        if let [only] = self.arrangements[..] {
            return self.solve_known(only, info, total, coverage);
        }
        if coverage < MIN_COVERAGE {
            return FitState::NarrowView { coverage };
        }
        let Some(inverse) = invert(&info) else {
            return FitState::NarrowView { coverage };
        };

        let scored = self.scores(&inverse, total);
        let (share, fit, field) = scored[0];
        if share > MAX_RESIDUAL_SHARE || !FIELD_GAUSS.contains(&field) {
            return FitState::NoFit {
                residual_share: share,
            };
        }
        if scored.get(1).is_some_and(|next| share > DECISIVE * next.0) {
            return FitState::Undecided;
        }
        FitState::Fitted {
            fit,
            field,
            residual_share: share,
            coverage,
            doubt: DMat3::ZERO,
            firm: true,
        }
    }

    /// With the axes known: the offset, and how far to trust it, from however little the head has
    /// turned.
    ///
    /// Least squares as above, started from "what is left is no field, give or take
    /// `EARTH_GAUSS`", which decides only the directions the head has not turned about. The doubt
    /// is what that start and the readings' own error leave open, and how much the windows
    /// disagree with each other.
    fn solve_known(&self, arrangement: HardIron, info: DMat3, total: f64, coverage: f64) -> FitState {
        let p = arrangement.matrix();
        let sums: Vec<(DVec3, DVec3)> = self.windows.iter().map(|w| w.sums(p)).collect();
        let mean = sums.iter().map(|s| s.1).sum::<DVec3>() / total;
        let prior = (DOUBT_GAUSS / EARTH_GAUSS).powi(2);
        let Some(inverse) = invert(&(info + DMat3::IDENTITY * prior)) else {
            return FitState::NarrowView { coverage };
        };
        let says = |w: &Window, (rm, m): &(DVec3, DVec3)| *m - w.sum_r.transpose() * *rm / w.n;
        let mut rhs = mean * prior;
        for (w, s) in self.windows.iter().zip(&sums) {
            rhs += says(w, s);
        }
        let offset = inverse * rhs;

        let mut disagree = DMat3::ZERO;
        let (mut squares, mut field) = (0.0, 0.0);
        for (w, s) in self.windows.iter().zip(&sums) {
            let own = DMat3::IDENTITY * w.n - w.sum_r.transpose() * w.sum_r / w.n;
            let off = says(w, s) - own * offset;
            disagree += outer(off, off);
            let f = (s.0 - w.sum_r * offset) / w.n;
            squares += w.sum_mm - 2.0 * offset.dot(s.1) + w.n * offset.length_squared()
                - w.n * f.length_squared();
            field += f.length() * w.n;
        }
        let field = field / total;
        let doubt = inverse
            * (disagree + (info + DMat3::IDENTITY * prior) * DOUBT_GAUSS.powi(2))
            * inverse;

        // How well the field's horizontal part is known, along itself: too long or too short a
        // field turns the wrong amount for a given turn of the head. (Across itself it only makes
        // the heading wrong by a constant, which nothing here minds.)
        let mut share = 0.0;
        for (w, s) in self.windows.iter().zip(&sums) {
            let r = w.sum_r * (1.0 / w.n);
            let f = s.0 / w.n - r * offset;
            let level = DVec3::new(f.x, f.y, 0.0);
            let there = r.transpose() * level.normalize_or_zero();
            share += w.n * (there.dot(doubt * there)).max(0.0).sqrt() / level.length().max(1e-6);
        }
        if share / total > MAX_DOUBT_SHARE {
            return FitState::NarrowView { coverage };
        }
        let residual_share = (squares.max(0.0) / total).sqrt() / field.max(1e-6);
        if residual_share > MAX_RESIDUAL_SHARE || !FIELD_GAUSS.contains(&field) {
            return FitState::NoFit { residual_share };
        }
        FitState::Fitted {
            fit: HardIron { offset, ..arrangement },
            field,
            residual_share,
            coverage,
            doubt,
            firm: coverage >= MIN_COVERAGE,
        }
    }

    /// Every arrangement, scored by how steady the field it leaves is: (share of the field
    /// left unexplained, the fit, Earth's field), best first.
    fn scores(&self, inverse: &DMat3, total: f64) -> Vec<(f64, HardIron, f64)> {
        let mut scored: Vec<(f64, HardIron, f64)> = self
            .arrangements
            .iter()
            .map(|arrangement| {
                let p = arrangement.matrix();
                let sums: Vec<(DVec3, DVec3)> = self.windows.iter().map(|w| w.sums(p)).collect();
                let mut rhs = DVec3::ZERO;
                for (w, (rm, m)) in self.windows.iter().zip(&sums) {
                    rhs += *m - w.sum_r.transpose() * *rm / w.n;
                }
                let c = *inverse * rhs;
                let mut squares = 0.0;
                let mut field = 0.0;
                for (w, (rm, m)) in self.windows.iter().zip(&sums) {
                    let f = (*rm - w.sum_r * c) / w.n;
                    squares += w.sum_mm - 2.0 * c.dot(*m) + w.n * c.length_squared()
                        - w.n * f.length_squared();
                    field += f.length() * w.n;
                }
                let field = field / total;
                let rms = (squares.max(0.0) / total).sqrt();
                (
                    rms / field.max(1e-6),
                    HardIron {
                        offset: c,
                        ..*arrangement
                    },
                    field,
                )
            })
            .collect();
        scored.sort_by(|a, b| a.0.total_cmp(&b.0));
        scored
    }

    /// For looking at a recording: coverage so far and every arrangement's score, whatever the
    /// thresholds would decide. `None` until there are samples and some rotation at all.
    pub fn ranking(&self) -> Option<(f64, Vec<(f64, HardIron, f64)>)> {
        let total: f64 = self.windows.iter().map(|w| w.n).sum();
        if total < 1.0 {
            return None;
        }
        let mut info = DMat3::ZERO;
        for w in &self.windows {
            info += DMat3::IDENTITY * w.n - w.sum_r.transpose() * w.sum_r / w.n;
        }
        let inverse = invert(&info)?;
        Some((min_eigenvalue(&info) / total, self.scores(&inverse, total)))
    }
}

/// The smallest eigenvalue of a symmetric 3×3 matrix, in closed form.
fn min_eigenvalue(m: &DMat3) -> f64 {
    let a = |r: usize, c: usize| m.col(c)[r];
    let p1 = a(0, 1).powi(2) + a(0, 2).powi(2) + a(1, 2).powi(2);
    if p1 < 1e-18 {
        return a(0, 0).min(a(1, 1)).min(a(2, 2));
    }
    let q = (a(0, 0) + a(1, 1) + a(2, 2)) / 3.0;
    let p2 = (a(0, 0) - q).powi(2) + (a(1, 1) - q).powi(2) + (a(2, 2) - q).powi(2) + 2.0 * p1;
    let p = (p2 / 6.0).sqrt();
    let b = (*m - DMat3::IDENTITY * q) * (1.0 / p);
    let r = (b.determinant() / 2.0).clamp(-1.0, 1.0);
    let phi = r.acos() / 3.0;
    // The three are q + 2p·cos(phi + 2πk/3); the smallest is k = 1.
    q + 2.0 * p * (phi + 2.0 * std::f64::consts::PI / 3.0).cos()
}

fn outer(a: DVec3, b: DVec3) -> DMat3 {
    DMat3::from_cols(a * b.x, a * b.y, a * b.z)
}

fn invert(m: &DMat3) -> Option<DMat3> {
    let det = m.determinant();
    (det.abs() > 1e-12).then(|| m.inverse())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A head that looks around: yaw sweeping ±60°, pitch ±20° at another rate, a little roll.
    fn head(t: f64) -> DQuat {
        let yaw = 60f64.to_radians() * (t * 0.21).sin();
        let pitch = 20f64.to_radians() * (t * 0.13).sin();
        let roll = 5f64.to_radians() * (t * 0.37).sin();
        DQuat::from_rotation_z(yaw) * DQuat::from_rotation_y(pitch) * DQuat::from_rotation_x(roll)
    }

    /// What a magnetometer arranged by `truth` reads at `q`, with the glasses' own field added.
    fn reading(q: DQuat, truth: &HardIron, field: DVec3) -> DVec3 {
        let arranged = q.inverse() * field + truth.offset;
        // Undo the arrangement: raw[axis] = arranged[row] * sign.
        let mut raw = DVec3::ZERO;
        for (row, (axis, sign)) in truth.axes.iter().enumerate() {
            raw[*axis] = arranged[row] * sign;
        }
        raw
    }

    fn run(fit: &mut HardIronFit, truth: &HardIron, seconds: f64, motion: impl Fn(f64) -> DQuat) {
        let field = DVec3::new(0.14, 0.02, -0.08);
        let dt = 0.001;
        let mut noise = 0x2545F4914F6CDD1Du64;
        let mut jitter = || {
            noise ^= noise << 13;
            noise ^= noise >> 7;
            noise ^= noise << 17;
            (noise as f64 / u64::MAX as f64 - 0.5) * 0.004
        };
        let steps = (seconds / dt) as usize;
        for i in 0..steps {
            let t = i as f64 * dt;
            let q = motion(t);
            let m = reading(q, truth, field) + DVec3::new(jitter(), jitter(), jitter());
            fit.feed(q, 10.0, m, dt);
        }
    }

    /// What the recordings and the Deck's own wear gave (docs/xreal-air.md), out of the table.
    #[test]
    fn the_air_s_magnetometer_sits_as_it_was_measured() {
        let spec = spatiand_hmd::device::by_name("XREAL Air").unwrap();
        let imu = AxisMap::from_mounting(spec.sensor_axes.unwrap()).unwrap();
        let known = layout(&imu, spec.mag_axes.unwrap()).unwrap();
        assert_eq!(known, [(1, 1.0), (0, 1.0), (2, -1.0)]);
        assert!(arrangements(None).iter().any(|a| a.axes == known));
        assert_eq!(arrangements(Some(known)).len(), 1);
    }

    #[test]
    fn an_offset_bigger_than_the_field_is_found() {
        // HoloFrame's measurement: about 0.25 G of offset against about 0.16 G of field.
        let truth = HardIron {
            axes: [(0, 1.0), (1, 1.0), (2, 1.0)],
            offset: DVec3::new(0.18, -0.12, 0.13),
        };
        let mut fit = HardIronFit::new();
        run(&mut fit, &truth, 240.0, head);
        match fit.state() {
            FitState::Fitted { fit, field, .. } => {
                assert_eq!(fit.axes, truth.axes);
                assert!(
                    (fit.offset - truth.offset).length() < 0.002,
                    "fitted {:?}, truth {:?}",
                    fit.offset,
                    truth.offset
                );
                assert!((field - 0.162).abs() < 0.01, "field {field}");
            }
            other => panic!("expected a fit, got {other:?}"),
        }
    }

    #[test]
    fn axes_that_are_not_the_gyros_are_found_too() {
        let truth = HardIron {
            axes: [(1, -1.0), (0, 1.0), (2, -1.0)],
            offset: DVec3::new(-0.2, 0.05, 0.1),
        };
        let mut fit = HardIronFit::new();
        run(&mut fit, &truth, 240.0, head);
        match fit.state() {
            FitState::Fitted { fit, .. } => {
                // Found as its negative, which is the same thing: see `arrangements`.
                assert_eq!(
                    fit.axes,
                    [(1, 1.0), (0, -1.0), (2, 1.0)],
                    "found {}",
                    fit.axes_summary()
                );
                assert!((fit.offset + truth.offset).length() < 0.01);
            }
            other => panic!("expected a fit, got {other:?}"),
        }
    }

    #[test]
    fn only_turning_left_and_right_is_not_enough() {
        let truth = HardIron {
            offset: DVec3::new(0.1, 0.1, 0.1),
            ..HardIron::NONE
        };
        let mut fit = HardIronFit::new();
        run(&mut fit, &truth, 240.0, |t| {
            DQuat::from_rotation_z(60f64.to_radians() * (t * 0.21).sin())
        });
        assert!(
            matches!(fit.state(), FitState::NarrowView { .. }),
            "got {:?}",
            fit.state()
        );
    }

    #[test]
    fn a_field_that_turns_with_nothing_is_not_fitted() {
        // Readings that follow no field at all: every arrangement leaves a mess.
        let mut fit = HardIronFit::new();
        let mut i = 0u64;
        let dt = 0.001;
        for step in 0..240_000 {
            let t = step as f64 * dt;
            i = i.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let r = |s: u32| ((i >> s) & 0xffff) as f64 / 65535.0 - 0.5;
            fit.feed(head(t), 10.0, DVec3::new(r(0), r(16), r(32)) * 0.6, dt);
        }
        assert!(
            matches!(fit.state(), FitState::NoFit { .. } | FitState::Undecided),
            "got {:?}",
            fit.state()
        );
    }

    #[test]
    fn the_smallest_eigenvalue_is_right() {
        let m = DMat3::from_cols(
            DVec3::new(2.0, 1.0, 0.0),
            DVec3::new(1.0, 2.0, 0.0),
            DVec3::new(0.0, 0.0, 5.0),
        );
        assert!((min_eigenvalue(&m) - 1.0).abs() < 1e-9);
    }
}

