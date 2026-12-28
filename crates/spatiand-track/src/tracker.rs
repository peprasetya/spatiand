//! 3DoF orientation from the glasses' IMU.
//!
//! Ported from HoloFrame's `HeadTracker.swift`. **The tuning constants below are measured,
//! not chosen** — each one has a failure mode attached, recorded in the comments. Retune only
//! with a reason and a way to check.
//!
//! A complementary filter: integrate the gyro for responsiveness, and lean on gravity to stop
//! pitch and roll drifting. Yaw has no such reference and *will* drift, so the defences are
//! gyro-bias estimation while you sit still, a deadband on what survives it, a magnetic
//! anchor, and an explicit recentre.
//!
//! Bias estimation is the single highest-value part. These glasses read roughly
//! `(+0.6, −0.9, −0.7)` deg/s at rest — measured again on this hardware, and matching what
//! HoloFrame recorded. Left uncorrected that is over 45 degrees of yaw drift per minute.

use glam::{DMat3, DQuat, DVec3};
use spatiand_hmd::ImuSample;

use crate::axis::AxisMap;
use crate::compass::{CompassRun, CompassState};
use crate::hard_iron::{plausible, FitState, HardIron, HardIronFit, Layout, FIELD_GAUSS};

/// Worn this long, in seconds, without an offset, and ordinary wear is not going to find it.
const COMPASS_WANTED_AFTER_S: f64 = 300.0;
/// Looks around this many windows running have to say otherwise before an offset measured on
/// purpose is given up for theirs...
const DISAGREE_WINDOWS: u32 = 3;
/// ...and by this much, in gauss, if the axes are the same: past what either can be wrong by.
const DISAGREE_GAUSS: f64 = 0.06;

/// How many times its doubt a passing answer of wear has to be from an offset that was firmly
/// measured before it is taken instead, `DISAGREE_WINDOWS` running.
const DISAGREE_DOUBTS: f64 = 3.0;

/// How far the glasses' own field may have moved once they have been handled, in gauss: 0.09
/// between two wearings of the buddy's.
const HANDLED_DOUBT_GAUSS: f64 = 0.1;

/// The anchor is not called holding where it is in more doubt than this, in degrees, and finds
/// nothing past it to put right.
const HOLDING_DOUBT_DEG: f64 = 10.0;

/// Over how many seconds the error is averaged that a recentre takes for none, in seconds, and the
/// most of it in degrees that one reading counts for: a look aside puts it tens of degrees out for a
/// moment.
const RECENTRE_ERROR_S: f64 = 5.0;
const RECENTRE_ERROR_DEG: f64 = 10.0;

/// Over how many seconds it is judged whether the anchor is holding.
const ANCHOR_SHOWN_S: f64 = 2.0;

/// Euler angles in degrees, already recentred.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Euler {
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct TrackerConfig {
    /// How strongly gravity pulls pitch/roll back per second. Higher tracks gravity faster
    /// but makes the view swim under linear acceleration.
    pub gravity_gain: f64,
    /// A sample only counts as still below this bias-corrected rate, in deg/s.
    ///
    /// Deliberately tight. A loose gate is worse than no gate: a slow deliberate head turn
    /// sits underneath it and gets averaged in as though it were zero-offset. That closes a
    /// feedback loop — the view drifts, you turn slowly to follow it, your turn is learned as
    /// bias, the drift grows. The symptom is drift that *worsens* the longer you sit still.
    pub stillness_rate_threshold: f64,
    /// Before any bias is known the corrected rate *is* the raw rate — around 1.2 deg/s on
    /// these glasses — so the first estimate needs a looser gate or it is never made.
    pub initial_stillness_threshold: f64,
    /// ...and only if the accelerometer is within this much of 1 g.
    pub stillness_accel_tolerance: f64,
    /// Samples of continuous stillness before the estimate is trusted (~2 s at 1 kHz). Long,
    /// because the quantity being measured is a few hundredths of a deg/s.
    pub samples_to_calibrate: u32,
    /// A still window only teaches the bias if the samples in it spread less than this, in
    /// deg/s: still like a desk, not still like a head.
    ///
    /// The rate gate asks whether a window's *average* is small, and a head holding still
    /// passes it — breathing, pulse and posture sway well under a degree per second. But two
    /// seconds of sway do not average to zero, and every window accepted taught the estimate a
    /// few tenths of a deg/s of real head motion as sensor offset, which then integrated
    /// without end. HoloFrame replayed real recordings under a scripted head: a gently swaying
    /// head drifted over 80 degrees in four minutes, an unmoving one none. Sway shows in the
    /// spread even when the mean is small; sensor noise on a desk is several times tighter.
    /// The first estimate keeps the loose gate, so glasses put on before starting still
    /// calibrate — anything is better than the raw bias.
    pub stillness_noise_limit: f64,
    /// The spread a window may have and still give the *first* estimate, in deg/s. Looser than
    /// `stillness_noise_limit`, because a head is never desk-still and some estimate is far
    /// better than none; tight enough to refuse a turn in progress. A still head reads about
    /// 0.45 on these glasses.
    pub first_estimate_spread: f64,
    /// Rates below this, in deg/s, are faded toward zero before integration.
    ///
    /// Whatever bias survives estimation still integrates, and 0.05 deg/s left running for
    /// three minutes is nine degrees of world walking away from you. Scaling by
    /// `speed²/(speed² + deadband²)` leaves the rotation *axis* untouched and only ever
    /// touches the angle.
    ///
    /// It used to be 0.4, and that is not free: the loss depends on speed, so it does not
    /// cancel. Reading drifts slowly along a line and snaps back fast, losing more of the slow
    /// half every time — 14 degrees in six minutes at 0.4, 2 at 0.15, replayed against real
    /// sensor data. With the bias learned from desk-still windows, remembered between sessions
    /// and corrected by the magnetic anchor, far less reaches this point.
    pub drift_deadband: f64,
    /// How much smoothed motion, in deg/s, switches the deadband off entirely.
    ///
    /// The deadband is for a head that is holding still, and a head that is moving should not
    /// pay for it. Scaling by speed alone does not know the difference: a slow deliberate
    /// turn is exactly what a deadband eats, so reading — drifting slowly along a line and
    /// snapping back fast — loses a share of every slow half and none of the fast ones, and
    /// the loss accumulates in one direction for as long as the reading goes on. That is
    /// drift the tracker *causes*, and no amount of bias estimation removes it.
    ///
    /// So the squelch is faded out as the head starts moving, measured on the smoothed rate
    /// rather than the instantaneous one, which is the difference between "this head is
    /// moving" and "this sample is noisy". Still means still: at rest the deadband is exactly
    /// what it was.
    pub deadband_until: f64,

    // --- magnetic anchor ---
    /// Samples averaged before the anchor is fixed (~10 s at 1 kHz).
    pub mag_samples_to_anchor: u32,
    pub mag_strength_tolerance: f64,
    pub mag_inclination_tolerance: f64,
    pub mag_deadzone: f64,
    /// Correction authority while still, deg/s. Small enough to be invisible.
    pub mag_slow_rate: f64,
    /// ...and while the head is moving, where a correction is hidden by the motion itself.
    pub mag_fast_rate: f64,
    pub mag_gain: f64,
    /// How much a persistent heading error corrects the gyro bias itself, in deg/s of bias
    /// per degree of error per second. The integral half of the anchor: see
    /// `update_magnetic_anchor`.
    ///
    /// Slow on purpose. At 0.02, as it was until 2026-12-27, a step of three degrees -- the glasses'
    /// own field coming to be known better, a look aside -- was taken for a gyro that drifts by
    /// 0.2 deg/s within ten seconds, and the view ran on past the mark: 6.8 degrees in the half
    /// minute after the buddy had recentred. In four recordings the trim went from nothing to 0.23
    /// where 0.03 was wanted; twenty times slower it stays near that, and the view moves half as
    /// much or less.
    pub mag_bias_gain: f64,
    /// The fastest the integral learns, in deg/s of bias per second, however large the error.
    pub mag_bias_slew: f64,
    /// The most that integral may ever add, in deg/s, and the most it may be wrong by.
    ///
    /// **The bound that was missing.** The integral was slew-limited and otherwise free, so a
    /// heading error that persisted — a reference measured against a field that has since
    /// changed, a hard-iron offset that is not quite right — moved the bias as far as it
    /// liked, a degree per second in a minute, and left it there when the anchor gave up. The
    /// recorded symptom is a session whose yaw bias wandered between +0.15 and −1.36 deg/s
    /// while the anchor reported itself "holding" 36 degrees off: the world sliding away,
    /// sometimes left, sometimes right, at up to a degree a second.
    ///
    /// What the integral is *for* is a bias estimate that is a little stale — a few tenths of
    /// a deg/s. Anything beyond that is not bias, so this is where honesty about its job
    /// turns into a number.
    pub mag_trim_limit: f64,
    /// Above this heading error, in degrees, the integral stops learning.
    ///
    /// A large error is a statement about the *reference*, not about the gyro. The
    /// proportional half still pulls the heading back; only the part that teaches the bias
    /// holds off, because what it would learn is the reference's mistake.
    pub mag_trim_within: f64,
    /// Above this heading error, in degrees, held for [`mag_relearn_after`](Self::mag_relearn_after)
    /// seconds, the anchor stops believing its own reference and measures a new one.
    pub mag_relearn_beyond: f64,
    pub mag_relearn_after: f64,
    /// How long, in seconds, the field may differ in strength or dip from the reference's
    /// before the reference is given up and measured again where the glasses now are.
    ///
    /// A magnet passing by is over in seconds and the old reference is right again after
    /// it. Glasses that have *moved* -- picked up off a desk beside a laptop and put on, or
    /// carried to another room -- are in a field that is never coming back, and an anchor
    /// that waits for it has switched itself off for the rest of the session.
    pub mag_changed_after: f64,
    /// How long the trim takes to fade once the anchor is no longer accepted, in seconds.
    ///
    /// A paused anchor gives back what it took. Leaving it in place is what turned "the
    /// magnetometer has stopped helping" into "the magnetometer has broken the gyro".
    pub mag_trim_decay_s: f64,
    pub magnetic_anchor_enabled: bool,
}

impl Default for TrackerConfig {
    fn default() -> Self {
        Self {
            gravity_gain: 0.4,
            stillness_rate_threshold: 1.0,
            initial_stillness_threshold: 2.5,
            stillness_accel_tolerance: 0.08,
            samples_to_calibrate: 2000,
            stillness_noise_limit: 0.3,
            first_estimate_spread: 0.8,
            drift_deadband: 0.15,
            deadband_until: 2.0,
            mag_samples_to_anchor: 10_000,
            mag_strength_tolerance: 0.15,
            mag_inclination_tolerance: 10.0,
            mag_deadzone: 0.5,
            mag_slow_rate: 0.05,
            mag_fast_rate: 2.0,
            mag_gain: 0.1,
            mag_bias_gain: 0.001,
            mag_bias_slew: 0.001,
            mag_trim_limit: 0.25,
            mag_trim_within: 10.0,
            mag_relearn_beyond: 25.0,
            mag_relearn_after: 20.0,
            mag_changed_after: 30.0,
            mag_trim_decay_s: 120.0,
            magnetic_anchor_enabled: true,
        }
    }
}

/// What the magnetic anchor is doing. `locked == false` with `failures > 0` means the field
/// here was too incoherent to anchor to, and the tracker is flying on gyro and gravity alone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MagneticStatus {
    /// Whether the magnetometer's own offset is known. Without it the anchor does not run.
    pub hard_iron: Option<HardIron>,
    /// How measuring that offset is going.
    pub fit: FitState,
    pub locked: bool,
    pub accepted: bool,
    pub error_deg: f64,
    /// How far wrong the offset can make the heading where the head now faces, in degrees.
    pub doubt_deg: f64,
    /// How far the anchor has turned the view since the last recentre, in degrees.
    pub turned_deg: f64,
    pub failures: u32,
}

impl MagneticStatus {
    /// Whether the anchor is holding the heading: the glasses' own field is known, where Earth's
    /// points has been learned, and the field here is still that one.
    pub fn holding(&self) -> bool {
        self.hard_iron.is_some() && self.locked && self.accepted
    }

    /// What a buddy is shown of it, `has_magnetometer` being whether the glasses have ever sent a
    /// reading worth the name.
    pub fn shown(&self, has_magnetometer: bool) -> AnchorShown {
        if !has_magnetometer {
            AnchorShown::NoCompass
        } else if self.holding() {
            AnchorShown::Holding
        } else {
            AnchorShown::NotYet
        }
    }
}

/// The anchor in the one word a buddy needs: whether the compass keeps the room from turning now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnchorShown {
    /// The compass is holding the heading.
    Holding,
    /// There is a compass, and it is not in use at the moment: the glasses' own field is still
    /// being measured, they were just handled, or the field here makes no sense.
    NotYet,
    /// No compass at all: nothing to say.
    #[default]
    NoCompass,
}

/// Where the field points, as it was measured: from the readings themselves, so that when the
/// glasses' own field comes to be known better the same reference can be read again through that.
/// Throwing it away instead would accept as forward however far the room had turned by then.
#[derive(Debug, Clone, Copy, PartialEq)]
struct MagReference {
    /// The mean of the readings, their axes arranged, turned into the world: the field and the
    /// glasses' own, together.
    world: DVec3,
    /// The mean attitude they were taken at, which is what the glasses' own field is turned by.
    attitude: DMat3,
}

impl MagReference {
    const NONE: MagReference = MagReference { world: DVec3::ZERO, attitude: DMat3::ZERO };

    /// The field alone, in the world, through this offset.
    fn field(&self, offset: DVec3) -> DVec3 {
        self.world - self.attitude * offset
    }

    /// This one with the world turned about its vertical, in degrees to the left.
    fn turned(&self, degrees: f64) -> MagReference {
        let by = DMat3::from_rotation_z(degrees.to_radians());
        MagReference { world: by * self.world, attitude: by * self.attitude }
    }
}

pub struct HeadTracker {
    config: TrackerConfig,
    axes: AxisMap,

    /// Orientation of the head in the world frame.
    q: DQuat,
    gyro_bias: DVec3,
    bias_accumulator: DVec3,
    bias_squares: DVec3,
    /// The bias as of the last desk-still window, and so worth remembering for next time.
    desk_bias: Option<DVec3>,
    still_samples: u32,
    calibrated: bool,
    last_timestamp: u64,
    seeded: bool,

    /// Bias-corrected angular velocity in the body frame, rad/s. Kept so the renderer can
    /// predict forward and cancel the frame of latency between reading the pose and photons
    /// reaching the eye.
    angular_velocity: DVec3,
    /// Bias-corrected rate smoothed over ~100 ms. The stillness gate reads this rather than
    /// the instantaneous rate: at 1 kHz, noise alone trips a 1 deg/s threshold often enough
    /// that a two-second window of "continuous" stillness never completes.
    stillness_rate: DVec3,
    seconds_since_bias_update: f64,

    /// The magnetometer's own offset and axis arrangement. `None` until measured or restored,
    /// and until then the anchor does not run: see `hard_iron.rs`.
    hard_iron: Option<HardIron>,
    hard_iron_fit: HardIronFit,
    /// How the magnetometer sits, where the device table says it: see `hard_iron::layout`.
    mag_layout: Option<Layout>,
    /// How far wrong `hard_iron` can be: `FitState::Fitted`'s `doubt`. Zero for one measured on
    /// purpose or remembered.
    hard_iron_doubt: DMat3,
    /// Whether `hard_iron` is right whichever way the head faces.
    hard_iron_firm: bool,
    /// Whether `hard_iron` was measured on purpose (`compass.rs`) rather than during wear.
    on_purpose: bool,
    /// Windows running in which wear has said something else than what was measured on purpose.
    disagreed: u32,
    /// The measurement on purpose, while it runs and until its answer has been shown.
    compass: Option<CompassRun>,
    /// Whether a magnetometer reading worth the name has ever come.
    mag_seen: bool,
    /// How strong the last real reading was, in gauss, the glasses' own field included.
    mag_raw: f64,
    /// How long, in seconds, taking out the glasses' own field has not left Earth's.
    mag_not_earth_for: f64,
    /// Seconds on a head, which is to say not lying still.
    worn_for: f64,
    mag_reference: Option<MagReference>,
    /// Being gathered for the next reference: sums, and of the field's strength.
    mag_accumulator: MagReference,
    mag_strength_accumulator: f64,
    mag_samples: u32,
    /// Whether the anchor is holding the heading, as it is told: see `note_anchor`.
    mag_accepted: bool,
    /// The share of the last seconds' samples it has worked on.
    mag_working: f64,
    mag_error: f64,
    /// The same over the last seconds: what a recentre finds not yet put right.
    mag_error_mean: f64,
    /// How far wrong the offset can make the heading where the head now faces, in degrees.
    mag_doubt: f64,
    /// How far the anchor has turned the view since the last recentre, in degrees, its trim of
    /// the bias included: how far the room would have turned without it.
    mag_turned: f64,
    /// Seconds since the last recentre.
    since_recentre: f64,
    mag_failures: u32,
    /// What the anchor's integral has added to the bias, kept apart from the bias itself.
    ///
    /// Separate because the two are learned from different things and one of them is allowed
    /// to be wrong: the bias comes from holding still and is worth remembering between
    /// sessions, while this comes from a magnetic reference that may turn out to be a
    /// fiction. Bounded by `mag_trim_limit`, faded out when the anchor is not being believed,
    /// and never saved.
    mag_trim: DVec3,
    /// How long the heading error has been beyond `mag_relearn_beyond`, in seconds.
    mag_lost_for: f64,
    /// How long the field's strength or dip has been unlike the reference's, in seconds.
    mag_changed_for: f64,

    /// Seconds of continuous near-stillness. The glasses have no wear sensor, so this stands
    /// in for "taken off and put down".
    idle_accumulator: f64,

    // Subtracted from reported angles, so recentring never disturbs the filter itself.
    //
    // Pitch is included as well as yaw. Gravity fixes what "level" means in the world, but
    // not where the world should sit relative to your face: the glasses rest at an angle on
    // your nose, so looking comfortably straight ahead is several degrees off level. Roll is
    // deliberately NOT offset — you always want the horizon level with the real one.
    yaw_offset: f64,
    pitch_offset: f64,
}

impl HeadTracker {
    pub fn new(axes: AxisMap, config: TrackerConfig) -> Self {
        Self {
            config,
            axes,
            q: DQuat::IDENTITY,
            gyro_bias: DVec3::ZERO,
            bias_accumulator: DVec3::ZERO,
            bias_squares: DVec3::ZERO,
            desk_bias: None,
            still_samples: 0,
            calibrated: false,
            last_timestamp: 0,
            seeded: false,
            angular_velocity: DVec3::ZERO,
            stillness_rate: DVec3::ZERO,
            seconds_since_bias_update: 0.0,
            hard_iron: None,
            hard_iron_fit: HardIronFit::new(),
            mag_layout: None,
            hard_iron_doubt: DMat3::ZERO,
            hard_iron_firm: true,
            on_purpose: false,
            disagreed: 0,
            compass: None,
            mag_seen: false,
            mag_raw: 0.0,
            mag_not_earth_for: 0.0,
            worn_for: 0.0,
            mag_reference: None,
            mag_accumulator: MagReference::NONE,
            mag_strength_accumulator: 0.0,
            mag_samples: 0,
            mag_accepted: false,
            mag_working: 0.0,
            mag_error: 0.0,
            mag_error_mean: 0.0,
            mag_doubt: 0.0,
            mag_turned: 0.0,
            since_recentre: 0.0,
            mag_trim: DVec3::ZERO,
            mag_lost_for: 0.0,
            mag_changed_for: 0.0,
            mag_failures: 0,
            idle_accumulator: 0.0,
            yaw_offset: 0.0,
            pitch_offset: 0.0,
        }
    }

    /// Adopt a freshly measured mapping without restarting. The old orientation was built in
    /// the wrong frame, so the filter is reseeded rather than carried over.
    pub fn set_axes(&mut self, axes: AxisMap) {
        let config = self.config;
        *self = Self::new(axes, config);
    }

    /// Other glasses, whose axes nothing says yet: what was learned of the last pair goes.
    pub fn forget_glasses(&mut self) {
        self.set_axes(self.axes);
    }

    pub fn axes(&self) -> AxisMap {
        self.axes
    }

    /// Fold one IMU sample into the estimate. Called at ~1 kHz.
    pub fn integrate(&mut self, raw: &ImuSample) {
        // Into the canonical frame first. The accelerometer is remapped too — gravity
        // correction must live in the same frame as the rates or the filter fights itself.
        let gyro = self.axes.apply(raw.gyro);
        let accel = self.axes.apply(raw.accel);
        let mag = self.axes.apply(raw.mag);

        // Device timestamps are nanoseconds. Guard the first sample and any hiccup.
        let mut dt = 0.001;
        if self.last_timestamp != 0 && raw.timestamp_ns > self.last_timestamp {
            let candidate = (raw.timestamp_ns - self.last_timestamp) as f64 * 1e-9;
            if candidate > 0.0 && candidate <= 0.1 {
                dt = candidate;
            }
        }
        self.last_timestamp = raw.timestamp_ns;

        // Starting from identity means several seconds of visible swim on every launch while
        // gravity pulls the estimate into place. Snap straight to the measured attitude on
        // the first usable sample instead; the filter then only maintains it. Yaw is
        // arbitrary here, which is fine — it has no reference anyway.
        if !self.seeded && (accel.length() - 1.0).abs() < 0.2 {
            self.q = quat_from_to(accel.normalize(), DVec3::Z);
            self.seeded = true;
        }

        let corrected = gyro - self.bias(); // deg/s
        self.stillness_rate = self.stillness_rate.lerp(corrected, 0.01);
        self.seconds_since_bias_update += dt;
        self.since_recentre += dt;
        self.mag_turned -= self.mag_trim.dot(self.q.inverse() * DVec3::Z) * dt;

        // Anything on a head shows constant small motion; a desk does not.
        if corrected.length() > 3.0 {
            self.idle_accumulator = 0.0;
        } else {
            self.idle_accumulator += dt;
        }

        if self.idle_accumulator < 30.0 {
            self.worn_for += dt;
        }
        if plausible(mag) {
            self.mag_seen = true;
            self.mag_raw = mag.length();
        }

        self.update_bias(gyro, accel);

        // --- predict from the gyro ---
        let mut rate = corrected * (std::f64::consts::PI / 180.0);
        let speed = rate.length();
        let deadband = self.config.drift_deadband * (std::f64::consts::PI / 180.0);
        // The denominator can never be zero, so this needs no guard for a stationary head.
        let squelch = (speed * speed) / (speed * speed + deadband * deadband);
        // ...and only while the head is still. See `deadband_until`.
        let quiet = (1.0 - self.stillness_rate.length() / self.config.deadband_until.max(1e-6))
            .clamp(0.0, 1.0);
        rate *= 1.0 - quiet * (1.0 - squelch);

        // Lightly smoothed, so prediction is driven by real motion rather than sensor noise.
        self.angular_velocity = self.angular_velocity.lerp(rate, 0.05);
        let angle = rate.length() * dt;
        if angle > 1e-9 {
            self.q = (self.q * DQuat::from_axis_angle(rate.normalize(), angle)).normalize();
        }

        if self.calibrated {
            let rate_dps = corrected.length();
            if self.hard_iron_fit.feed(self.q, rate_dps, mag, dt) {
                if self.hard_iron_fit.handled() {
                    self.forget_as_handled();
                } else {
                    self.adopt_fit();
                }
            }
        }
        match self.compass.as_mut().filter(|run| run.is_asking() && self.seeded) {
            // The anchor waits, holding what it has: it would turn the very orientation the
            // measurement is made against, and what steers it is what is being measured.
            Some(run) => {
                if let Some(fit) = run.feed(self.q, corrected.length(), mag, dt) {
                    self.set_measured_hard_iron(fit);
                }
            }
            // Nor by a head that is flicked round: the two chips are not read at the same instant.
            None if corrected.length() > crate::hard_iron::MAX_RATE_DPS => {}
            None => {
                let working = self.update_magnetic_anchor(mag, dt);
                self.note_anchor(working, dt);
            }
        }

        // --- correct pitch and roll against gravity ---
        // Only when the accelerometer is plausibly measuring gravity alone; during real head
        // movement it is measuring movement too and would drag the view around.
        if (accel.length() - 1.0).abs() >= 0.2 {
            return;
        }

        // An accelerometer at rest measures specific force, which points UP, not down.
        // Comparing it against world-down gives two anti-parallel vectors whose cross product
        // is ~0, so the correction quietly does nothing and pitch/roll drift.
        let measured_up = accel.normalize();
        // Where the filter currently thinks "up" is, expressed in the body frame.
        let expected_up = self.q.inverse() * DVec3::Z;
        // The correction is applied as q' = q * R, so R must rotate measured_up onto
        // expected_up — not the other way round. Getting it backwards drives the estimate
        // away from the measurement instead of toward it.
        let axis = measured_up.cross(expected_up);
        let sin_angle = axis.length();
        if sin_angle > 1e-9 {
            let correction = sin_angle.min(1.0).asin() * self.config.gravity_gain * dt;
            self.q = (self.q * DQuat::from_axis_angle(axis / sin_angle, correction)).normalize();
        }
    }

    /// Track the gyro's zero offset whenever the glasses are held still.
    fn update_bias(&mut self, gyro: DVec3, accel: DVec3) {
        // The gate is tight once a bias is known, but relaxes the longer it has been since a
        // window was accepted. A first estimate taken while the glasses were being lifted
        // onto your face can be wrong by more than the tight gate is wide, and the gate is
        // measured against that same estimate — so without this it locks the door on its own
        // correction and drifts forever.
        let staleness = (self.seconds_since_bias_update / 60.0).min(3.0);
        let gate = if self.calibrated {
            self.config.stillness_rate_threshold * (1.0 + staleness)
        } else {
            self.config.initial_stillness_threshold
        };

        let still = self.stillness_rate.length() < gate
            && (accel.length() - 1.0).abs() < self.config.stillness_accel_tolerance;
        if !still {
            self.still_samples = 0;
            self.bias_accumulator = DVec3::ZERO;
            self.bias_squares = DVec3::ZERO;
            return;
        }
        // Raw, not corrected: bias is an absolute zero-offset, not an adjustment to the
        // estimate we already hold.
        self.bias_accumulator += gyro;
        self.bias_squares += gyro * gyro;
        self.still_samples += 1;
        if self.still_samples < self.config.samples_to_calibrate {
            return;
        }

        let measured = self.bias_accumulator / self.still_samples as f64;
        // Still like a desk, not still like a head: see `stillness_noise_limit`.
        let variance = self.bias_squares / self.still_samples as f64 - measured * measured;
        let spread = variance.max(DVec3::ZERO).element_sum().sqrt();
        let desk = spread < self.config.stillness_noise_limit;
        // Not even a first estimate from a head that is visibly moving. The loose rate gate lets
        // a slow turn through — a recording showed the first window accepted with the samples
        // spread 1.8 deg/s — and a first estimate is kept until a desk-still window replaces
        // it, which during wear never comes.
        if !self.calibrated && spread > self.config.first_estimate_spread {
            self.still_samples = 0;
            self.bias_accumulator = DVec3::ZERO;
            self.bias_squares = DVec3::ZERO;
            return;
        }
        if self.calibrated && !desk {
            self.still_samples = 0;
            self.bias_accumulator = DVec3::ZERO;
            self.bias_squares = DVec3::ZERO;
            return;
        }
        // Ease toward the new estimate rather than snapping, so a marginal window cannot jolt
        // the view. Heavier than it looks: windows are two seconds and the gate keeps
        // deliberate motion out of them, so each one is worth leaning on.
        self.gyro_bias = if self.calibrated {
            self.gyro_bias.lerp(measured, 0.25)
        } else {
            measured
        };
        self.calibrated = true;
        if desk {
            self.desk_bias = Some(self.gyro_bias);
            // The gyro's zero has just been measured, so what the compass had added to stand in for
            // that is over: kept, it is the only thing that still turns glasses lying on a table.
            self.mag_trim *= 0.75;
        }
        self.still_samples = 0;
        self.bias_accumulator = DVec3::ZERO;
        self.bias_squares = DVec3::ZERO;
        self.seconds_since_bias_update = 0.0;
    }

    /// Start from a bias measured in an earlier session instead of estimating one now.
    ///
    /// The first estimate is the fragile one: it must be allowed with a loose stillness test
    /// or glasses already on a face would never calibrate, and a head is never still, so a
    /// first estimate taken on one soaks up its sway and keeps it. This sensor's bias barely
    /// moves between sessions, so the last desk-still value is a far better start. Ignored if
    /// an estimate already exists.
    pub fn preset_bias(&mut self, bias: DVec3) {
        if self.calibrated {
            return;
        }
        self.gyro_bias = bias;
        self.calibrated = true;
        self.seconds_since_bias_update = 0.0;
    }

    /// The most recent desk-still bias, for remembering across sessions.
    pub fn desk_bias(&self) -> Option<DVec3> {
        self.desk_bias
    }

    /// Say how the magnetometer sits in these glasses, so that only its offset is to be found.
    pub fn set_magnetometer_layout(&mut self, layout: Option<Layout>) {
        self.mag_layout = layout;
        self.hard_iron_fit = HardIronFit::knowing(layout);
    }

    /// Adopt a magnetometer offset measured earlier (or `None` to switch the anchor off). The
    /// anchor's reference is learned again: one recorded through another offset means nothing.
    pub fn set_hard_iron(&mut self, hard_iron: Option<HardIron>) {
        self.hard_iron = hard_iron;
        self.on_purpose = false;
        self.hard_iron_doubt = DMat3::ZERO;
        self.hard_iron_firm = true;
        self.mag_not_earth_for = 0.0;
        self.mag_reference = None;
        self.mag_accumulator = MagReference::NONE;
        self.mag_strength_accumulator = 0.0;
        self.mag_samples = 0;
        self.mag_accepted = false;
        self.mag_working = 0.0;
        self.mag_error = 0.0;
        self.mag_error_mean = 0.0;
    }

    pub fn hard_iron(&self) -> Option<HardIron> {
        self.hard_iron
    }

    /// The offset if it is right whichever way the head faces.
    pub fn firm_hard_iron(&self) -> Option<HardIron> {
        self.hard_iron.filter(|_| self.hard_iron_firm)
    }

    /// Begin measuring the magnetometer on purpose. See [`crate::compass`].
    pub fn start_compass(&mut self) {
        self.compass = Some(CompassRun::new(self.mag_layout));
    }

    /// Where that measurement stands, or `None` when none is running.
    pub fn compass(&self) -> Option<CompassState> {
        self.compass.as_ref().map(CompassRun::state)
    }

    /// Put the measurement away: cancelled while it is still asking, or done being shown.
    pub fn stop_compass(&mut self) {
        self.compass = None;
    }

    /// Whether these glasses send magnetometer readings at all.
    pub fn has_magnetometer(&self) -> bool {
        self.mag_seen
    }

    /// How strong the last reading was, in gauss, the glasses' own field included; for the log.
    pub fn magnetometer_reads(&self) -> f64 {
        self.mag_raw
    }

    /// Whether the measurement would help: the glasses have been worn for some minutes and the
    /// yaw anchor has nothing it can trust -- no offset, or one from ordinary wear whose
    /// reference keeps having to be given up.
    pub fn compass_wanted(&self) -> bool {
        self.mag_seen
            && !self.on_purpose
            && self.worn_for >= COMPASS_WANTED_AFTER_S
            && (self.hard_iron.is_none() || self.mag_failures >= 3)
    }

    /// Adopt an offset measured on purpose, now or in an earlier session. Unlike one from
    /// ordinary wear it is not refined afterwards: see `adopt_fit`.
    pub fn set_measured_hard_iron(&mut self, hard_iron: HardIron) {
        self.set_hard_iron(Some(hard_iron));
        self.on_purpose = true;
        self.disagreed = 0;
        self.mag_failures = 0;
        self.mag_changed_for = 0.0;
        self.mag_lost_for = 0.0;
        self.mag_trim = DVec3::ZERO;
        // What was gathered before may be about glasses that have changed since.
        self.hard_iron_fit = HardIronFit::knowing(self.mag_layout);
    }

    /// Whether the offset in use was measured on purpose, and so is worth remembering as such.
    pub fn hard_iron_on_purpose(&self) -> bool {
        self.on_purpose
    }

    /// The glasses have been in somebody's hands. What the anchor learned meanwhile is about that,
    /// and where they sit now their own field is near what it was and no more: so the reference
    /// is taken anew once they are at rest on a head, and the offset is in doubt until wear has
    /// said better. One measured on purpose stays trusted, as ever.
    fn forget_as_handled(&mut self) {
        if self.mag_reference.is_some() {
            log::info!("the glasses were handled; the yaw anchor starts again when they are worn");
        }
        let (kept, on_purpose) = (self.hard_iron, self.on_purpose);
        self.set_hard_iron(kept);
        self.on_purpose = on_purpose;
        self.mag_trim = DVec3::ZERO;
        self.mag_changed_for = 0.0;
        self.mag_lost_for = 0.0;
        self.disagreed = 0;
        if !on_purpose {
            self.hard_iron_doubt = DMat3::IDENTITY * HANDLED_DOUBT_GAUSS.powi(2);
            self.hard_iron_firm = false;
        }
    }

    /// Whether how the magnetometer sits is known, and wear so finds its offset in a minute or two.
    pub fn knows_magnetometer_layout(&self) -> bool {
        self.mag_layout.is_some()
    }

    /// Take the fit's answer if it has one that differs from what is in use.
    fn adopt_fit(&mut self) {
        let FitState::Fitted { fit, doubt, firm, .. } = self.hard_iron_fit.state() else {
            self.disagreed = 0;
            return;
        };
        let Some(current) = self.hard_iron else {
            self.set_hard_iron(Some(fit));
            self.hard_iron_doubt = doubt;
            self.hard_iron_firm = firm;
            return;
        };
        let apart = fit.offset - current.offset;
        // Six movements made for it know the offset better than an hour of glancing about, so
        // what was measured on purpose stays -- unless the glasses themselves have changed, by a
        // magnetic clip-on or a new cover, and wear says so clearly and goes on saying it.
        // Likewise one that was firm, against a buddy who has only sat still since.
        if self.on_purpose || (self.hard_iron_firm && !firm) {
            let same = current.axes == fit.axes
                && if firm {
                    apart.length() <= DISAGREE_GAUSS
                } else {
                    let past = doubt + DMat3::IDENTITY * (DISAGREE_GAUSS / DISAGREE_DOUBTS).powi(2);
                    apart.dot(past.inverse() * apart) <= DISAGREE_DOUBTS.powi(2)
                };
            self.disagreed = if same { 0 } else { self.disagreed + 1 };
            if self.disagreed < DISAGREE_WINDOWS {
                return;
            }
            self.disagreed = 0;
            log::info!("the glasses' own field is no longer what was measured before; using what wear says");
            self.set_hard_iron(Some(fit));
        } else if current.axes != fit.axes {
            self.set_hard_iron(Some(fit));
        } else if apart.length() > 0.004 || !self.hard_iron_firm {
            // Known better, not another field: the reference stays, read through the new offset.
            self.hard_iron = Some(fit);
            self.mag_not_earth_for = 0.0;
        } else {
            return;
        }
        self.hard_iron_doubt = doubt;
        self.hard_iron_firm = firm;
    }

    /// Nudge yaw back toward the magnetic anchor.
    ///
    /// This is not a compass and never asks where north is. It records where the field points
    /// in the WORLD frame at startup and treats that as the anchor. A field bent 40 degrees
    /// off true north by nearby electronics serves just as well, because the only thing
    /// required of it is to be the same field a minute later.
    ///
    /// Returns whether it is steering by this sample: not with no reading, no reference, a field
    /// unlike the reference's, or a reference too far out to be believed.
    fn update_magnetic_anchor(&mut self, mag: DVec3, dt: f64) -> bool {
        if !self.config.magnetic_anchor_enabled || !self.seeded || self.hard_iron_fit.handled() {
            self.fade_trim(dt);
            return false;
        }
        // Not without the glasses' own field taken out. Uncorrected it is bigger than Earth's,
        // and the anchor steers toward a heading tens of degrees wrong: see `hard_iron.rs`.
        let Some(hard_iron) = self.hard_iron else {
            self.fade_trim(dt);
            return false;
        };
        if !plausible(mag) {
            self.fade_trim(dt);
            return false;
        }
        let arranged = hard_iron.arrange(mag);
        let mag = arranged - hard_iron.offset;
        let strength = mag.length();
        if strength <= 1e-9 {
            self.fade_trim(dt);
            return false;
        }

        // What is left has to be Earth's. When it goes on not being, the glasses have been near a
        // magnet, or had one put on, since their own field was measured: steering by what is left,
        // which turns with the head, would turn the room with it.
        if !FIELD_GAUSS.contains(&strength) {
            self.mag_not_earth_for += dt;
            if self.mag_not_earth_for >= self.config.mag_changed_after {
                log::warn!(
                    "the glasses' own field is not what was measured any more ({strength:.2} G left \
                     where Earth's is under {:.0}); it has to be measured again",
                    FIELD_GAUSS.end()
                );
                self.set_hard_iron(None);
                self.hard_iron_fit = HardIronFit::knowing(self.mag_layout);
            }
            self.fade_trim(dt);
            return false;
        }
        self.mag_not_earth_for = 0.0;

        let world = self.q * (mag / strength);
        let horizontal = (world.x * world.x + world.y * world.y).sqrt();
        // A near-vertical field carries almost no heading: the horizontal component is what
        // encodes yaw, and dividing by one this small amplifies noise without bound.
        if horizontal <= 0.15 {
            self.fade_trim(dt);
            return false;
        }
        let inclination = (-world.z).atan2(horizontal);

        // With the offset in doubt by as much as all that is level of the field, a turn of the view
        // is always within the doubt, so nothing would ever stop one the anchor itself had begun.
        let along = self.q.inverse() * DVec3::new(world.x, world.y, 0.0).normalize();
        let unknown = along.dot(self.hard_iron_doubt * along).max(0.0).sqrt();
        if unknown > crate::hard_iron::MAX_DOUBT_SHARE * strength * horizontal {
            self.mag_doubt = 0.0;
            self.mag_error = 0.0;
            self.fade_trim(dt);
            return false;
        }

        let Some(reference) = self.mag_reference else {
            // Wait for a trustworthy attitude before deciding what "the field" is — anchoring
            // to a pose the filter has not settled into bakes in that error.
            if !self.calibrated {
                self.fade_trim(dt);
                return false;
            }
            self.mag_accumulator.world += self.q * arranged;
            self.mag_accumulator.attitude += DMat3::from_quat(self.q);
            self.mag_strength_accumulator += strength;
            self.mag_samples += 1;
            if self.mag_samples < self.config.mag_samples_to_anchor {
                return false;
            }

            let n = self.mag_samples as f64;
            let mean = MagReference {
                world: self.mag_accumulator.world / n,
                attitude: self.mag_accumulator.attitude * (1.0 / n),
            };
            let coherence = mean.field(hard_iron.offset).length() / (self.mag_strength_accumulator / n);
            // A mean much shorter than the samples that formed it means they disagreed about
            // direction, so there is no single field here to anchor to. Better to stay on gyro
            // alone than to nail yaw to a fiction.
            if coherence > 0.9 {
                self.mag_reference = Some(mean);
                self.mag_error_mean = 0.0;
            } else {
                self.mag_failures += 1;
            }
            self.mag_samples = 0;
            self.mag_accumulator = MagReference::NONE;
            self.mag_strength_accumulator = 0.0;
            self.fade_trim(dt);
            return false;
        };

        // How far wrong the offset can make the field, with the head turned from where the
        // reference was taken to where it is now: nothing there, and more the further it looks.
        let turned = DMat3::from_quat(self.q) - reference.attitude;
        let doubt = turned * self.hard_iron_doubt * turned.transpose();
        let reference = reference.field(hard_iron.offset);
        let level = reference.truncate().length().max(1e-6);
        let across = DVec3::new(-reference.y, reference.x, 0.0) / level;
        self.mag_doubt = (across.dot(doubt * across).max(0.0).sqrt() / level).to_degrees();
        let doubt_share = 2.0 * (doubt.x_axis.x + doubt.y_axis.y + doubt.z_axis.z).max(0.0).sqrt()
            / reference.length().max(1e-6);

        // Both gates compare against what was measured when the anchor was set, never against
        // textbook values for Earth's field. A permanently distorted but uniform field is
        // fine; a field that has CHANGED is not, and that is the real distinction.
        let reference_strength = reference.length().max(1e-6);
        let reference_inclination = (-reference.z).atan2(level);
        let strength_off = (strength - reference_strength).abs() / reference_strength;
        let inclination_off = (inclination - reference_inclination).abs().to_degrees();
        if strength_off >= self.config.mag_strength_tolerance + doubt_share
            || inclination_off >= self.config.mag_inclination_tolerance + doubt_share.to_degrees()
        {
            self.mag_changed_for += dt;
            if self.mag_changed_for >= self.config.mag_changed_after {
                log::info!(
                    "the field has been unlike the magnetic reference for {:.0} s (strength \
                     {:+.0}%, dip {:+.0} deg); measuring a new one here",
                    self.mag_changed_for,
                    (strength / reference_strength - 1.0) * 100.0,
                    (inclination - reference_inclination).to_degrees()
                );
                self.mag_reference = None;
                self.mag_samples = 0;
                self.mag_accumulator = MagReference::NONE;
                self.mag_strength_accumulator = 0.0;
                self.mag_changed_for = 0.0;
                self.mag_lost_for = 0.0;
                self.mag_failures += 1;
            }
            self.fade_trim(dt);
            return false;
        }
        // Counted down, not cleared: a field at the edge of the tolerance passes now and then.
        self.mag_changed_for = (self.mag_changed_for - dt).max(0.0);

        let mut error = reference.y.atan2(reference.x) - world.y.atan2(world.x);
        while error > std::f64::consts::PI {
            error -= 2.0 * std::f64::consts::PI;
        }
        while error < -std::f64::consts::PI {
            error += 2.0 * std::f64::consts::PI;
        }
        // Only what the offset cannot be the cause of is put right.
        let doubted = self.mag_doubt.to_radians();
        error = error.signum() * (error.abs() - doubted).max(0.0);
        self.mag_error = error * 180.0 / std::f64::consts::PI;

        // **A reference can be wrong, and saying so is part of the job.** An error of tens of
        // degrees that does not go away is not a gyro that has drifted — the proportional
        // half would have pulled that back long ago — it is a reference measured against a
        // field that has since changed, or a hard-iron offset that was never right. Holding
        // on to it and calling that "holding" is how the anchor came to report itself in
        // charge while it was 36 degrees out. So it is dropped, the trim it taught is given
        // back, and a new reference is measured from where we are now.
        if self.mag_error.abs() >= self.config.mag_relearn_beyond {
            self.mag_lost_for += dt;
            if self.mag_lost_for >= self.config.mag_relearn_after {
                log::info!(
                    "the magnetic reference was {:.0} deg out for {:.0} s; measuring a new one",
                    self.mag_error,
                    self.mag_lost_for
                );
                self.mag_reference = None;
                self.mag_samples = 0;
                self.mag_accumulator = MagReference::NONE;
                self.mag_strength_accumulator = 0.0;
                self.mag_lost_for = 0.0;
                self.mag_failures += 1;
            }
            self.fade_trim(dt);
            return false;
        }
        self.mag_lost_for = 0.0;

        let shown = self.mag_error.clamp(-RECENTRE_ERROR_DEG, RECENTRE_ERROR_DEG);
        self.mag_error_mean += (shown - self.mag_error_mean) * (dt / RECENTRE_ERROR_S).min(1.0);

        // It steers only while it says that it holds. At the edge of any of the limits above one
        // sample in some passes, and those few would turn the view with the clock amber.
        if !self.mag_accepted {
            self.fade_trim(dt);
            return self.mag_doubt <= HOLDING_DOUBT_DEG;
        }

        // The anchor corrects the BIAS, not only the heading.
        //
        // Nudging the heading alone cannot keep up with a bias that is off: the nudge is
        // capped at a crawl while you hold still, so that it stays invisible, and a bias error
        // of a few tenths of a deg/s outruns it — the view slides and the anchor trails
        // behind. A persistent heading error IS a measurement of that bias error, so folding a
        // little of it into the bias removes the cause. The integral half of a PI controller;
        // the nudge below is the proportional half. Slew-limited, so a field that is subtly
        // wrong in some directions cannot teach it something wrong quickly.
        if self.config.mag_bias_gain > 0.0 && self.mag_error.abs() <= self.config.mag_trim_within
        {
            let vertical = self.q.inverse() * DVec3::Z;
            let slew = self.config.mag_bias_slew;
            let adjust = (self.config.mag_bias_gain * self.mag_error).clamp(-slew, slew) * dt;
            self.mag_trim -= vertical * adjust;
            // The bound. Without it the slew limit only decides how *long* it takes to go
            // wrong by any amount at all.
            let limit = self.config.mag_trim_limit;
            if self.mag_trim.length() > limit {
                self.mag_trim = self.mag_trim.normalize() * limit;
            }
        }

        if self.mag_error.abs() <= self.config.mag_deadzone {
            // Facing so far from where the reference was taken that it can say little: not holding,
            // and what it taught is not kept up on no evidence.
            if self.mag_doubt > HOLDING_DOUBT_DEG {
                self.fade_trim(dt);
                return false;
            }
            return true;
        }

        // Correct faster while the head is moving. A degree per second of yaw correction is
        // invisible mid-turn and glaring when you are holding still on a line of text, so the
        // authority follows the motion that hides it — which also means ordinary use erases
        // accumulated error long before it becomes visible.
        let speed = self.angular_velocity.length() * 180.0 / std::f64::consts::PI;
        let limit = (self.config.mag_slow_rate
            + (self.config.mag_fast_rate - self.config.mag_slow_rate) * (speed / 20.0).min(1.0))
            * std::f64::consts::PI
            / 180.0;
        let step = (error * self.config.mag_gain * dt).clamp(-limit * dt, limit * dt);
        // Pre-multiplied: this is a rotation about the WORLD's vertical, not the head's.
        // Post-multiplying would tilt the horizon whenever you were not upright.
        self.q = (DQuat::from_axis_angle(DVec3::Z, step) * self.q).normalize();
        self.mag_turned += step.to_degrees();
        true
    }

    /// Whether the anchor is holding, for the log and the mark before the clock, from whether it
    /// worked on each sample: most of the last seconds say so. A field at the edge of what is let
    /// through passes one sample and not the next, a reading in some hundreds is empty, and neither
    /// is news.
    fn note_anchor(&mut self, working: bool, dt: f64) {
        let now = if working { 1.0 } else { 0.0 };
        self.mag_working += (now - self.mag_working) * (dt / ANCHOR_SHOWN_S).min(1.0);
        if self.mag_working > 0.8 {
            self.mag_accepted = true;
        } else if self.mag_working < 0.2 {
            self.mag_accepted = false;
        }
    }

    /// Give back what the anchor taught, while it is not being believed.
    ///
    /// Exponential, over `mag_trim_decay_s`, so a moment's disturbance costs nothing and a
    /// magnetometer that has genuinely stopped working leaves the tracker where it found it
    /// rather than poisoned.
    fn fade_trim(&mut self, dt: f64) {
        if self.mag_trim == DVec3::ZERO {
            return;
        }
        let keep = (-dt / self.config.mag_trim_decay_s.max(1e-6)).exp();
        self.mag_trim *= keep;
        if self.mag_trim.length() < 1e-6 {
            self.mag_trim = DVec3::ZERO;
        }
    }

    // --- output ---

    /// Orientation in the world frame, without recentring applied.
    pub fn orientation(&self) -> DQuat {
        self.q
    }

    /// Orientation with recentring applied — what the renderer should use.
    pub fn recentred_orientation(&self) -> DQuat {
        self.apply_offsets(self.q)
    }

    fn apply_offsets(&self, q: DQuat) -> DQuat {
        // Yaw is a world-vertical rotation (pre-multiply); pitch is about the head's own
        // right axis (post-multiply). Mixing the two up tilts the horizon.
        let yaw = DQuat::from_axis_angle(DVec3::Z, -self.yaw_offset.to_radians());
        let pitch = DQuat::from_axis_angle(DVec3::Y, self.pitch_offset.to_radians());
        (yaw * q * pitch).normalize()
    }

    pub fn magnetic_status(&self) -> MagneticStatus {
        MagneticStatus {
            hard_iron: self.hard_iron,
            fit: self.hard_iron_fit.state(),
            locked: self.mag_reference.is_some(),
            accepted: self.mag_accepted,
            error_deg: self.mag_error,
            doubt_deg: self.mag_doubt,
            turned_deg: self.mag_turned,
            failures: self.mag_failures,
        }
    }

    /// Whether the compass is in use, for the mark before the clock.
    pub fn anchor_shown(&self) -> AnchorShown {
        self.magnetic_status().shown(self.has_magnetometer())
    }

    pub fn is_bias_calibrated(&self) -> bool {
        self.calibrated
    }

    pub fn gyro_bias(&self) -> DVec3 {
        self.gyro_bias
    }

    /// What the filter subtracts: the bias learned from holding still, plus whatever the
    /// magnetic anchor has trimmed it by. Only the first half is ever remembered.
    pub fn bias(&self) -> DVec3 {
        self.gyro_bias + self.mag_trim
    }

    /// What the anchor's integral is currently adding, for the log.
    pub fn mag_trim(&self) -> DVec3 {
        self.mag_trim
    }

    /// Seconds the glasses have been essentially motionless.
    pub fn idle_seconds(&self) -> f64 {
        self.idle_accumulator
    }

    /// False until the first usable sample has been folded in.
    pub fn has_samples(&self) -> bool {
        self.seeded
    }

    pub fn euler_degrees(&self) -> Euler {
        self.euler_of(self.q)
    }

    /// Where the head will be `seconds` from now, assuming it keeps turning at the current
    /// rate.
    ///
    /// There is roughly a frame between latching the pose and photons arriving, and over that
    /// gap a real head turn has moved on. Extrapolating closes most of it, which is what makes
    /// the world feel nailed to the room rather than dragged behind you. Capped so a fast
    /// flick cannot overshoot wildly — overshoot reads far worse than a little lag.
    pub fn predicted_orientation(&self, seconds: f64, max_degrees: f64) -> DQuat {
        let rate = self.angular_velocity;
        let speed = rate.length();
        if speed <= 1e-6 || seconds <= 0.0 {
            return self.apply_offsets(self.q);
        }
        let limit = max_degrees.to_radians();
        let angle = (speed * seconds).min(limit);
        let predicted = (self.q * DQuat::from_axis_angle(rate / speed, angle)).normalize();
        self.apply_offsets(predicted)
    }

    fn euler_of(&self, o: DQuat) -> Euler {
        let (w, x, y, z) = (o.w, o.x, o.y, o.z);
        // Frame is X forward, Y left, Z up (right-handed). By the right-hand rule that makes
        // rotation about +Y a pitch DOWN, so it is negated here to report the more natural
        // "positive means looking up".
        let yaw = (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z));
        let sin_pitch = 2.0 * (w * y - z * x);
        let pitch_down = if sin_pitch.abs() >= 1.0 {
            (std::f64::consts::FRAC_PI_2).copysign(sin_pitch)
        } else {
            sin_pitch.asin()
        };
        let roll = (2.0 * (w * x + y * z)).atan2(1.0 - 2.0 * (x * x + y * y));

        let to_deg = 180.0 / std::f64::consts::PI;
        // Wrap yaw into -180..180 so crossing the seam does not fling the view across.
        let mut relative_yaw = yaw * to_deg - self.yaw_offset;
        while relative_yaw > 180.0 {
            relative_yaw -= 360.0;
        }
        while relative_yaw < -180.0 {
            relative_yaw += 360.0;
        }
        Euler {
            yaw: relative_yaw,
            pitch: -pitch_down * to_deg - self.pitch_offset,
            roll: roll * to_deg,
        }
    }

    /// Make wherever you are looking now the centre of the world.
    ///
    /// Takes yaw and pitch, so this fixes both "the world is off to one side" and "the world
    /// sits too low". Roll is left alone — the horizon should stay level with the real one.
    ///
    /// Deliberately manual: doing it automatically would fight you the moment you wanted to
    /// hold your gaze off-centre, for example on a window at the edge of the view.
    pub fn recenter(&mut self) {
        // The one record of how far a room had turned: a buddy who recentres is saying it had.
        // It includes wherever they were looking, so it is a clue and not a measurement.
        let e = self.euler_degrees();
        log::info!(
            "recentred {:.0} s after the last time, facing {:+.1} deg to the left of what was \
             forward and {:+.1} up; the yaw anchor {}, having turned the view by {:+.1} deg since",
            self.since_recentre,
            e.yaw,
            e.pitch,
            if self.mag_accepted { "was holding" } else { "was not holding" },
            self.mag_turned
        );
        self.since_recentre = 0.0;
        self.mag_turned = 0.0;
        // Whatever the anchor had still to put right is right now, by the buddy's own word: left to
        // it, it would turn the view away from what they have just called forward.
        // Paused, it does not know how much that is, so it learns anew where the field points.
        self.mag_reference = self
            .mag_reference
            .filter(|_| self.mag_accepted)
            .map(|r| r.turned(-self.mag_error_mean));
        self.mag_error_mean = 0.0;
        self.yaw_offset = 0.0;
        self.pitch_offset = 0.0;
        let e = self.euler_of(self.q);
        self.yaw_offset = e.yaw;
        self.pitch_offset = e.pitch;
    }
}

/// Shortest-arc rotation taking `from` onto `to`. Both must be unit vectors.
fn quat_from_to(from: DVec3, to: DVec3) -> DQuat {
    let dot = from.dot(to).clamp(-1.0, 1.0);
    if dot > 1.0 - 1e-12 {
        return DQuat::IDENTITY;
    }
    if dot < -1.0 + 1e-12 {
        // Antiparallel: any perpendicular axis is a valid 180 degree rotation, but it must
        // actually be perpendicular, so pick whichever basis vector is least aligned.
        let axis = if from.x.abs() < 0.9 {
            DVec3::X
        } else {
            DVec3::Y
        };
        let perp = from.cross(axis).normalize();
        return DQuat::from_axis_angle(perp, std::f64::consts::PI);
    }
    let axis = from.cross(to);
    DQuat::from_xyzw(axis.x, axis.y, axis.z, 1.0 + dot).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(t_ns: u64, gyro: DVec3, accel: DVec3, mag: DVec3) -> ImuSample {
        ImuSample {
            timestamp_ns: t_ns,
            gyro,
            accel,
            mag,
            temperature_c: None,
        }
    }

    /// A still headset: gravity up, a plausible field, and a constant gyro bias.
    fn still_stream(tracker: &mut HeadTracker, bias: DVec3, count: u64) {
        for i in 0..count {
            tracker.integrate(&sample(
                i * 1_000_000,
                bias,
                DVec3::new(0.0, 0.0, 1.0),
                DVec3::new(0.21, 0.0, -0.21),
            ));
        }
    }

    #[test]
    fn seeds_immediately_from_gravity() {
        let mut t = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
        assert!(!t.has_samples());
        t.integrate(&sample(
            0,
            DVec3::ZERO,
            DVec3::new(0.0, 0.0, 1.0),
            DVec3::ZERO,
        ));
        assert!(t.has_samples(), "must not need seconds of swim to settle");
    }

    #[test]
    fn learns_the_gyro_bias_and_stops_drifting() {
        // This is the highest-value behaviour in the whole crate: the real hardware reads
        // about (+0.6, -0.9, -0.7) deg/s at rest, which is 45+ deg/min of yaw if ignored.
        let bias = DVec3::new(0.64, -0.86, -0.73);
        let mut t = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
        still_stream(&mut t, bias, 3000);
        assert!(t.is_bias_calibrated(), "2 s of stillness should calibrate");
        let learned = t.gyro_bias();
        assert!(
            (learned - bias).length() < 0.05,
            "learned {learned:?} but the truth is {bias:?}"
        );
    }

    #[test]
    fn residual_bias_does_not_walk_the_world_away() {
        // The end-to-end property that matters. With bias estimation and the deadband, a
        // still headset must stay put over a long run.
        let bias = DVec3::new(0.64, -0.86, -0.73);
        let mut t = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
        still_stream(&mut t, bias, 3000);
        let before = t.euler_degrees().yaw;
        still_stream(&mut t, bias, 60_000); // a further minute at 1 kHz
        let drift = (t.euler_degrees().yaw - before).abs();
        assert!(drift < 1.0, "yaw drifted {drift} deg in a minute at rest");
    }

    #[test]
    fn integrates_a_real_turn_at_the_right_rate() {
        let mut t = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
        // Turning left at 30 deg/s about +Z for one second.
        for i in 0..1000u64 {
            t.integrate(&sample(
                i * 1_000_000,
                DVec3::new(0.0, 0.0, 30.0),
                DVec3::new(0.0, 0.0, 1.0),
                DVec3::ZERO,
            ));
        }
        let yaw = t.euler_degrees().yaw;
        assert!(
            (yaw - 30.0).abs() < 2.0,
            "expected ~30 deg of yaw, got {yaw}"
        );
    }

    #[test]
    fn gravity_pulls_pitch_back_rather_than_pushing_it_away() {
        // The sign trap: comparing specific force against world-DOWN makes the correction
        // quietly do nothing, and getting the inverse backwards drives the estimate away.
        let mut t = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
        t.integrate(&sample(
            0,
            DVec3::ZERO,
            DVec3::new(0.0, 0.0, 1.0),
            DVec3::ZERO,
        ));
        // Inject a false pitch by integrating a burst, then feed level gravity and check the
        // error shrinks rather than grows.
        for i in 1..200u64 {
            t.integrate(&sample(
                i * 1_000_000,
                DVec3::new(0.0, 50.0, 0.0),
                DVec3::new(0.0, 0.0, 1.0),
                DVec3::ZERO,
            ));
        }
        let tilted = t.euler_degrees().pitch.abs();
        for i in 200..20_000u64 {
            t.integrate(&sample(
                i * 1_000_000,
                DVec3::ZERO,
                DVec3::new(0.0, 0.0, 1.0),
                DVec3::ZERO,
            ));
        }
        let settled = t.euler_degrees().pitch.abs();
        assert!(
            settled < tilted * 0.5,
            "gravity should pull pitch back: {tilted} -> {settled}"
        );
    }

    #[test]
    fn recenter_zeroes_yaw_and_pitch_but_not_roll() {
        let mut t = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
        for i in 0..1000u64 {
            t.integrate(&sample(
                i * 1_000_000,
                DVec3::new(0.0, 0.0, 30.0),
                DVec3::new(0.0, 0.0, 1.0),
                DVec3::ZERO,
            ));
        }
        assert!(t.euler_degrees().yaw.abs() > 20.0);
        t.recenter();
        let e = t.euler_degrees();
        assert!(e.yaw.abs() < 1e-6, "yaw should be zeroed, got {}", e.yaw);
        assert!(
            e.pitch.abs() < 1e-6,
            "pitch should be zeroed, got {}",
            e.pitch
        );
    }

    #[test]
    fn prediction_is_capped_so_a_flick_cannot_overshoot() {
        let mut t = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
        for i in 0..1000u64 {
            t.integrate(&sample(
                i * 1_000_000,
                DVec3::new(0.0, 0.0, 400.0), // a violent flick
                DVec3::new(0.0, 0.0, 1.0),
                DVec3::ZERO,
            ));
        }
        let now = t.recentred_orientation();
        let ahead = t.predicted_orientation(0.5, 8.0); // absurd lookahead, tight cap
        let delta = now.inverse() * ahead;
        let angle = 2.0 * delta.w.abs().clamp(-1.0, 1.0).acos();
        assert!(
            angle.to_degrees() <= 8.5,
            "prediction exceeded its cap: {} deg",
            angle.to_degrees()
        );
    }

    #[test]
    fn zero_prediction_is_the_current_pose() {
        let mut t = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
        still_stream(&mut t, DVec3::ZERO, 100);
        let a = t.predicted_orientation(0.0, 8.0);
        let b = t.recentred_orientation();
        assert!((a.dot(b).abs() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn quat_from_to_handles_the_antiparallel_case() {
        // The degenerate case that produces NaN if the axis is not chosen carefully.
        let q = quat_from_to(DVec3::Z, -DVec3::Z);
        let rotated = q * DVec3::Z;
        assert!(
            (rotated + DVec3::Z).length() < 1e-9,
            "should rotate Z onto -Z, got {rotated:?}"
        );
        assert!(q.is_finite());
    }

    #[test]
    fn incoherent_field_is_refused_rather_than_anchored_to() {
        let cfg = TrackerConfig {
            // Shortened from 10 000 so the test does not have to simulate ten seconds.
            mag_samples_to_anchor: 200,
            ..TrackerConfig::default()
        };
        let mut t = HeadTracker::new(AxisMap::IDENTITY, cfg);
        // Told there is no offset, so the anchor runs at all.
        t.set_hard_iron(Some(HardIron::NONE));
        still_stream(&mut t, DVec3::ZERO, 2100); // get calibrated first
                                                 // A field pointing somewhere different every sample averages to nothing.
        for i in 0..400u64 {
            let a = i as f64;
            t.integrate(&sample(
                (2100 + i) * 1_000_000,
                DVec3::ZERO,
                DVec3::new(0.0, 0.0, 1.0),
                DVec3::new(0.3 * a.cos(), 0.3 * a.sin(), 0.0),
            ));
        }
        let s = t.magnetic_status();
        assert!(
            !s.locked,
            "must not anchor to a field with no single direction"
        );
        assert!(
            s.failures > 0,
            "and it should say so rather than stay silent"
        );
    }
}

/// Yaw against a known truth: a scripted head, the glasses' own field on top of Earth's, the
/// magnetometer's axes not the gyro's, and a bias that starts wrong. The drift-sim scenario
/// from HoloFrame, with the offset measured here rather than handed over.
#[cfg(test)]
mod drift_tests {
    use super::*;

    const DT: f64 = 0.001;
    const FIELD: DVec3 = DVec3::new(0.14, 0.03, -0.09);
    const TRUE_BIAS: DVec3 = DVec3::new(0.85, 0.57, -0.74);

    fn looking_around(t: f64) -> DQuat {
        // Looking around a desk: slow glances left and right, up and down, a little roll —
        // and the sway no head is without, breathing and pulse, a few tenths of a degree.
        // Without it a scripted head is stiller than any desk at the slow end of each glance,
        // and teaches the bias its own motion.
        let sway = |f: f64, phase: f64| (t * f * std::f64::consts::TAU + phase).sin();
        let yaw = 50f64.to_radians() * (t * 0.11).sin()
            + 15f64.to_radians() * (t * 0.47).sin()
            + 0.4f64.to_radians() * sway(0.25, 0.0)
            + 0.05f64.to_radians() * sway(1.2, 1.0);
        let pitch = 18f64.to_radians() * (t * 0.07).sin() - 8f64.to_radians()
            + 0.3f64.to_radians() * sway(0.25, 2.0);
        let roll = 4f64.to_radians() * (t * 0.31).sin() + 0.2f64.to_radians() * sway(0.3, 0.5);
        DQuat::from_rotation_z(yaw) * DQuat::from_rotation_y(pitch) * DQuat::from_rotation_x(roll)
    }

    fn yaw_of(q: DQuat) -> f64 {
        (2.0 * (q.w * q.z + q.x * q.y))
            .atan2(1.0 - 2.0 * (q.y * q.y + q.z * q.z))
            .to_degrees()
    }

    /// Three minutes of looking around, then reading: small sway, eyes drifting slowly right
    /// along a line and snapping back — where a deadband and a slow anchor lose the most.
    fn then_reading(t: f64) -> DQuat {
        if t < 180.0 {
            return looking_around(t);
        }
        let line = (t - 180.0) % 6.0;
        // 12 degrees over five and a half seconds, back in half a second.
        let along = if line < 5.5 { line / 5.5 } else { 1.0 - (line - 5.5) / 0.5 };
        let sway = |f: f64, phase: f64| (t * f * std::f64::consts::TAU + phase).sin();
        let settle = ((t - 180.0) / 3.0).min(1.0);
        let yaw = looking_around(180.0).to_euler(glam::EulerRot::ZYX).0 * (1.0 - settle)
            + (12.0 * along - 6.0).to_radians() * settle
            + 0.4f64.to_radians() * sway(0.25, 0.0);
        let pitch = -12f64.to_radians() + 0.3f64.to_radians() * sway(0.25, 2.0);
        DQuat::from_rotation_z(yaw) * DQuat::from_rotation_y(pitch)
    }

    /// Runs `minutes` and returns the worst yaw error in the last minute, in degrees, measured
    /// from where yaw stood when the anchor took hold.
    fn run(
        mut tracker: HeadTracker,
        minutes: f64,
        truth: fn(f64) -> DQuat,
    ) -> (f64, HeadTracker) {
        let magnet = HardIron {
            axes: [(1, 1.0), (0, -1.0), (2, 1.0)],
            offset: DVec3::new(0.17, -0.13, 0.12),
        };
        let steps = (minutes * 60.0 / DT) as usize;
        let mut worst: f64 = 0.0;
        let start = yaw_of(truth(0.0));
        let mut offset = None;
        let mut accepted = 0u32;
        // Sensor noise, deterministic.
        let mut state = 0x9E3779B97F4A7C15u64;
        let mut noise = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state as f64 / u64::MAX as f64 - 0.5) * 2.0
        };
        for i in 0..steps {
            let t = i as f64 * DT;
            let (q0, q1) = (truth(t), truth(t + DT));
            let delta = q0.inverse() * q1;
            let (axis, angle) = delta.to_axis_angle();
            let rate = axis * angle.to_degrees() / DT;
            let arranged = q1.inverse() * FIELD + magnet.offset;
            let mut raw = DVec3::ZERO;
            for (row, (a, sign)) in magnet.axes.iter().enumerate() {
                raw[*a] = arranged[row] * sign;
            }
            tracker.integrate(&ImuSample {
                timestamp_ns: (i as u64 + 1) * 1_000_000,
                gyro: rate + TRUE_BIAS + DVec3::new(noise(), noise(), noise()) * 0.1,
                accel: q1.inverse() * DVec3::Z,
                mag: raw,
                temperature_c: None,
            });
            // The tracker's yaw is arbitrary at the start, and what drifted before the anchor
            // locked stays drifted — it holds a heading, it does not know the first one. What
            // matters is that yaw keeps the relation it had when the anchor took hold (or at
            // the start, with no anchor).
            let error = yaw_of(tracker.orientation()) - (yaw_of(q1) - start);
            let held = !tracker.config.magnetic_anchor_enabled
                || tracker.magnetic_status().locked;
            if !held {
                continue;
            }
            let offset = *offset.get_or_insert_with(|| {
                if std::env::var_os("DRIFT_LOG").is_some() {
                    eprintln!("held at {:.0} s: {:?}", t, tracker.magnetic_status());
                }
                error
            });
            let mut drift = error - offset;
            while drift > 180.0 {
                drift -= 360.0;
            }
            while drift < -180.0 {
                drift += 360.0;
            }
            if tracker.magnetic_status().accepted {
                accepted += 1;
            }
            if std::env::var_os("DRIFT_LOG").is_some() && i % 30_000 == 0 {
                eprintln!(
                    "{:4.0} s drift {drift:+6.2} bias z {:+.3} mag err {:+.2} accepted {:.0}%",
                    t,
                    tracker.gyro_bias().z - TRUE_BIAS.z,
                    tracker.magnetic_status().error_deg,
                    accepted as f64 / 300.0
                );
                accepted = 0;
            }
            if t > (minutes - 1.0) * 60.0 {
                worst = worst.max(drift.abs());
            }
        }
        (worst, tracker)
    }

    fn remembered_but_wrong() -> HeadTracker {
        let mut cfg = TrackerConfig::default();
        // Tuning knobs for trying values against these scenarios; the defaults are what ships.
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f64>().ok());
        if let Some(v) = env("MAG_KI") {
            cfg.mag_bias_gain = v;
        }
        if let Some(v) = env("MAG_GAIN") {
            cfg.mag_gain = v;
        }
        if let Some(v) = env("DEADBAND") {
            cfg.drift_deadband = v;
        }
        let mut t = HeadTracker::new(AxisMap::IDENTITY, cfg);
        // A bias remembered from last time, off by 0.15 deg/s on the vertical: nine degrees a
        // minute of drift, with the head never still enough to relearn it.
        t.preset_bias(TRUE_BIAS + DVec3::new(0.0, 0.0, 0.15));
        t
    }

    #[test]
    fn the_anchor_measures_the_offset_and_holds_yaw() {
        let (worst, tracker) = run(remembered_but_wrong(), 12.0, looking_around);
        let status = tracker.magnetic_status();
        assert!(
            status.hard_iron.is_some(),
            "the offset should have been measured: {:?}",
            status.fit
        );
        assert!(status.locked, "and the anchor locked");
        assert!(worst < 3.0, "yaw wandered {worst:.1} deg in the last minute");
    }

    #[test]
    fn without_the_anchor_the_same_head_drifts() {
        // The control: proof the scenario is hard, so the test above means something.
        let mut t = remembered_but_wrong();
        t.config.magnetic_anchor_enabled = false;
        let (worst, _) = run(t, 12.0, looking_around);
        assert!(worst > 20.0, "only {worst:.1} deg without an anchor");
    }

    #[test]
    fn reading_does_not_creep() {
        let (worst, tracker) = run(remembered_but_wrong(), 12.0, then_reading);
        assert!(tracker.magnetic_status().locked);
        assert!(worst < 2.0, "yaw crept {worst:.1} deg while reading");
    }

    /// The fault that was reported: a magnetic anchor that broke the gyro.
    ///
    /// Given a hard-iron offset that is wrong — which is what an undecided fit adopted, and
    /// what a field that has changed amounts to — the anchor sees a heading error that never
    /// goes away and its integral used to move the gyro bias as far as it liked to chase it.
    /// A recorded session wandered between +0.15 and −1.36 deg/s of yaw bias while reporting
    /// itself "holding" 36 degrees off.
    #[test]
    fn a_wrong_magnetic_reference_cannot_break_the_gyro() {
        let mut t = remembered_but_wrong();
        // Not the offset the field in `run` is actually built with: a plausible-looking
        // measurement of the wrong thing.
        t.set_hard_iron(Some(HardIron {
            axes: [(0, 1.0), (1, 1.0), (2, 1.0)],
            offset: DVec3::new(-0.20, 0.30, -0.05),
        }));
        let preset = t.gyro_bias();
        let (_, t) = run(t, 12.0, looking_around);
        let learned = t.gyro_bias();
        let used = t.bias();
        // The bias learned from holding still is the tracker's own; the anchor does not get
        // to write into it at all.
        assert!(
            (learned - preset).length() < 0.05,
            "the anchor moved the learned bias by {:.2} deg/s",
            (learned - preset).length()
        );
        // And what it adds on top is bounded, whatever it thinks it is seeing.
        let trim = (used - learned).length();
        if std::env::var_os("DRIFT_LOG").is_some() {
            eprintln!("wrong reference: learned moved {:.3}, trim {trim:.3} deg/s",
                (learned - preset).length());
        }
        assert!(
            trim <= TrackerConfig::default().mag_trim_limit + 1e-6,
            "the trim reached {trim:.2} deg/s"
        );
    }

    /// And when it gives up, it gives back.
    #[test]
    fn a_paused_anchor_returns_what_it_taught() {
        let mut t = remembered_but_wrong();
        t.config.mag_trim_decay_s = 5.0;
        t.set_hard_iron(Some(HardIron {
            axes: [(0, 1.0), (1, 1.0), (2, 1.0)],
            offset: DVec3::new(-0.20, 0.30, -0.05),
        }));
        let (_, mut t) = run(t, 6.0, looking_around);
        // The magnetometer stops making sense — a magnet nearby, a field that changed.
        let steps = (30.0 / DT) as usize;
        for i in 0..steps {
            t.integrate(&ImuSample {
                timestamp_ns: (i as u64 + 1) * 1_000_000 + 10_000_000_000,
                gyro: TRUE_BIAS,
                accel: DVec3::Z,
                mag: DVec3::splat(9.0),
                temperature_c: None,
            });
        }
        assert!(
            (t.bias() - t.gyro_bias()).length() < 0.01,
            "the trim was still {:.3} deg/s after the anchor stopped",
            (t.bias() - t.gyro_bias()).length()
        );
    }

    /// Glasses that start the session lying beside a laptop and are then put on: the field at
    /// the head is another field for good, and the anchor has to start again there.
    #[test]
    fn a_field_that_has_changed_for_good_is_anchored_to_again() {
        let mut t = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
        t.set_hard_iron(Some(HardIron::NONE));
        let feed = |t: &mut HeadTracker, from: u64, seconds: u64, mag: DVec3| {
            for i in 0..seconds * 1000 {
                t.integrate(&ImuSample {
                    timestamp_ns: (from * 1000 + i) * 1_000_000,
                    gyro: DVec3::ZERO,
                    accel: DVec3::Z,
                    mag,
                    temperature_c: None,
                });
            }
        };
        feed(&mut t, 0, 40, DVec3::new(0.21, 0.0, -0.21));
        assert!(t.magnetic_status().accepted, "no anchor in the first field");
        // Half as strong again, and dipping differently.
        let moved = DVec3::new(0.10, 0.30, -0.15);
        feed(&mut t, 40, 20, moved);
        assert!(!t.magnetic_status().accepted, "a changed field was believed at once");
        feed(&mut t, 60, 40, moved);
        let status = t.magnetic_status();
        assert!(status.locked && status.accepted, "the anchor never started again: {status:?}");
        assert!(status.error_deg.abs() < 2.0, "the new reference is {:.1} deg out", status.error_deg);
    }

    /// The other half of the same question: what the deadband is *worth* when the bias is
    /// wrong, which is the ordinary case on a head.
    #[test]
    fn measure_the_deadband_against_a_wrong_bias() {
        let wrong = |until: f64| {
            let mut t = remembered_but_wrong();
            t.config.magnetic_anchor_enabled = false;
            t.config.deadband_until = until;
            t
        };
        for (name, motion) in [
            ("looking around", looking_around as fn(f64) -> DQuat),
            ("reading", then_reading as fn(f64) -> DQuat),
        ] {
            let (always, _) = run(wrong(1e9), 12.0, motion);
            let (faded, _) = run(wrong(TrackerConfig::default().deadband_until), 12.0, motion);
            eprintln!("{name}: always on {always:.1} deg, faded {faded:.1} deg");
        }
    }

    /// The deadband's own drift, with nothing else to blame.
    ///
    /// A head whose bias is known exactly and no magnetic anchor at all: whatever yaw does
    /// now is the tracker's doing. Reading is the worst case, because it is slow one way and
    /// fast the other and the deadband only eats the slow half. Fading it out as the head
    /// starts moving is what stops that from accumulating — and this is the measurement,
    /// against the same run with the fade switched off.
    #[test]
    fn the_deadband_does_not_eat_a_slow_turn() {
        let perfect = |until: f64| {
            let mut cfg = TrackerConfig::default();
            cfg.magnetic_anchor_enabled = false;
            cfg.deadband_until = until;
            let mut t = HeadTracker::new(AxisMap::IDENTITY, cfg);
            t.preset_bias(TRUE_BIAS);
            t
        };
        // A very large `deadband_until` never fades: the deadband as it was.
        let (always, _) = run(perfect(1e9), 12.0, then_reading);
        let (faded, _) = run(perfect(TrackerConfig::default().deadband_until), 12.0, then_reading);
        if std::env::var_os("DRIFT_LOG").is_some() {
            eprintln!("deadband always on: {always:.2} deg; faded out: {faded:.2} deg");
        }
        assert!(
            faded < always * 0.5,
            "fading the deadband left {faded:.1} deg against {always:.1} deg"
        );
        assert!(faded < 2.0, "yaw still crept {faded:.1} deg with the bias exactly right");
    }
}

#[cfg(test)]
mod path_equivalence_tests {
    use super::*;
    use crate::axis::AxisMap;

    /// A stream of samples for a steady rotation about one sensor axis.
    fn stream(axis: usize, rate_dps: f64, seconds: f64) -> Vec<ImuSample> {
        let n = (seconds * 1000.0) as u64;
        (0..n)
            .map(|i| {
                let mut gyro = DVec3::ZERO;
                gyro[axis] = rate_dps;
                ImuSample {
                    timestamp_ns: i * 1_000_000,
                    gyro,
                    // Resting gravity on sensor +Z, the measured orientation of these glasses.
                    accel: DVec3::new(0.0, 0.0, 1.0),
                    mag: DVec3::ZERO,
                    temperature_c: None,
                }
            })
            .collect()
    }

    fn run(mut tracker: HeadTracker, samples: &[ImuSample]) -> Euler {
        for s in samples {
            tracker.integrate(s);
        }
        tracker.euler_degrees()
    }

    /// The measured map for the XREAL Air: yaw on sensor Z, pitch on X, roll on Y.
    fn measured() -> AxisMap {
        AxisMap {
            version: crate::axis::CURRENT_VERSION,
            yaw_axis: 2,
            yaw_sign: 1.0,
            pitch_axis: 0,
            pitch_sign: 1.0,
            roll_axis: 1,
            roll_sign: 1.0,
        }
    }

    #[test]
    fn adopting_a_map_matches_starting_with_it() {
        // The reported symptom: head tracking behaves correctly immediately after calibration
        // and is wrong on the next launch, with the same map in both cases. That can only be
        // true if these two paths disagree -- calibration reaches the tracker through
        // set_axes, a restart through new() -- so this pins them together.
        for axis in 0..3 {
            let samples = stream(axis, 30.0, 1.0);

            let adopted = {
                let mut t = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
                // Some history first, as there would be during calibration itself.
                for s in stream(axis, 5.0, 0.2).iter() {
                    t.integrate(s);
                }
                t.set_axes(measured());
                run(t, &samples)
            };
            let fresh = run(
                HeadTracker::new(measured(), TrackerConfig::default()),
                &samples,
            );

            let close = |a: f64, b: f64| (a - b).abs() < 0.5;
            assert!(
                close(adopted.yaw, fresh.yaw)
                    && close(adopted.pitch, fresh.pitch)
                    && close(adopted.roll, fresh.roll),
                "sensor axis {axis}: adopted {adopted:?} but fresh {fresh:?}"
            );
        }
    }

    #[test]
    fn a_map_survives_being_written_and_read_back() {
        // The other half of the same question: the map that gets saved has to be the map that
        // comes back, field for field, or the restart uses something else entirely.
        let map = measured();
        let text = toml::to_string_pretty(&map).expect("serialises");
        let back: AxisMap = toml::from_str(&text).expect("parses");
        assert_eq!(map, back, "round trip changed the map:\n{text}");

        for axis in 0..3 {
            let samples = stream(axis, 30.0, 1.0);
            let before = run(HeadTracker::new(map, TrackerConfig::default()), &samples);
            let after = run(HeadTracker::new(back, TrackerConfig::default()), &samples);
            assert_eq!(
                (
                    before.yaw.round(),
                    before.pitch.round(),
                    before.roll.round()
                ),
                (after.yaw.round(), after.pitch.round(), after.roll.round()),
                "sensor axis {axis} behaves differently after a round trip"
            );
        }
    }
}

/// The tracker's numbers for one fixed run, held to what they were under glam 0.29: a new glam
/// (or anything else) that changed a quaternion convention -- the order of a product, which way
/// a rotation turns, how Euler angles come out -- would move them.
#[cfg(test)]
mod pinned {
    use super::*;

    /// Two seconds still on the Air's map (bias learned, magnetometer anchored), then a turn
    /// about all three axes at once, with gravity and the field turning against it.
    fn run() -> HeadTracker {
        let mut t = HeadTracker::new(AxisMap::XREAL_AIR, TrackerConfig::default());
        for i in 0..6000u64 {
            let s = i as f64 / 1000.0;
            let moving = if s < 2.0 { 0.0 } else { (s - 2.0).min(1.0) };
            let gyro = DVec3::new(0.64 + 20.0 * moving, -0.86 - 35.0 * moving * (s * 3.0).sin(), -0.73 + 12.0 * moving);
            let tilt = 0.2 * moving * (s * 2.0).sin();
            let accel = DVec3::new(tilt.sin(), 0.05 * moving, tilt.cos());
            let mag = DVec3::new(0.21 * (s * 0.3 * moving).cos(), 0.21 * (s * 0.3 * moving).sin(), -0.21);
            t.integrate(&ImuSample { timestamp_ns: i * 1_000_000, gyro, accel, mag, temperature_c: None });
        }
        t
    }

    fn close(name: &str, got: &[f64], want: &[f64]) {
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            assert!((g - w).abs() <= 1e-9, "{name}[{i}] is {g}, was {w}: {got:?}");
        }
    }

    #[test]
    fn a_fixed_run_ends_where_it_did() {
        let t = run();
        close("orientation", &t.orientation().to_array(), &[
            -0.1064402582851056, 0.29161863830160034, 0.38219884017132927, 0.870375256876602,
        ]);
        let e = t.euler_degrees();
        close("euler", &[e.yaw, e.pitch, e.roll], &[48.28389042903334, -36.085934090913454, 2.6686515895165037]);
        close("predicted", &t.predicted_orientation(0.02, 10.0).to_array(), &[
            -0.11135029773634474, 0.293034550779638, 0.3850460545958999, 0.8680273031901325,
        ]);
        close("bias", &t.gyro_bias().to_array(), &[0.86, 0.64, -0.73]);
        let mut r = run();
        r.recenter();
        close("recentred", &r.recentred_orientation().to_array(), &[
            0.018818441030953228, 0.0, -0.013715568017026364, 0.9997288379711445,
        ]);
    }

    #[test]
    fn glams_rotations_turn_the_way_they_did() {
        // Each operation the tracker, the room and the apps lean on, on one rotation that is
        // neither about one axis nor small.
        let q = DQuat::from_axis_angle(DVec3::Z, 0.4) * DQuat::from_axis_angle(DVec3::Y, -0.3);
        close("q * X", &(q * DVec3::X).to_array(), &[0.879923176281257, 0.37202555194225956, 0.2955202066613395]);
        let (z, y, x) = q.to_euler(glam::EulerRot::ZYX);
        close("to_euler ZYX", &[z, y, x], &[0.4, -0.3, 0.0]);
        close("slerp", &q.slerp(DQuat::IDENTITY, 0.3).to_array(), &[
            0.020892648365978084, -0.10306667015054732, 0.13823811970760833, 0.98479997004876,
        ]);
        close("angle_between", &[q.angle_between(DQuat::IDENTITY)], &[0.49879354229904976]);
        close("DMat3::from_quat", &glam::DMat3::from_quat(q).to_cols_array(), &[
            0.8799231762812572, 0.37202555194225956, 0.2955202066613395,
            -0.3894183423086504, 0.9210609940028851, 0.0,
            -0.2721921352954314, -0.11508098899676866, 0.955336489125606,
        ]);
        let arc = glam::Quat::from_rotation_arc(glam::Vec3::X, glam::Vec3::new(0.0, 0.6, 0.8)).to_array();
        let want = [0.0, -0.56568545, 0.4242641, 0.70710677];
        assert!(arc.iter().zip(want).all(|(g, w)| (g - w).abs() <= 1e-6), "from_rotation_arc is {arc:?}");
    }
}
