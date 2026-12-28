//! What the head tracker has learned about the glasses' sensors, kept between sessions, and a
//! line in the log about how the magnetic anchor is doing.
//!
//! Two things are worth keeping. The gyro's resting offset: the first estimate of a session is
//! the fragile one, taken on a head that is never still, and this sensor's offset barely moves
//! from one day to the next. And the magnetometer's own field: without it the anchor does not
//! run at all, and measuring it takes a minute or two of wear. See
//! [`crate::hard_iron`].
//!
//! The log line is there because yaw drift is otherwise impossible to reason about after the
//! fact: whether the anchor was holding, still measuring, or refusing a field that made no
//! sense are three different problems that feel identical from inside the glasses.

use std::time::{Duration, Instant};

use crate::config::Remembered;
use crate::hard_iron::Layout;
use crate::{FitState, HeadTracker, Wear};

const LOG_EVERY: Duration = Duration::from_secs(30);
const SAVE_EVERY: Duration = Duration::from_secs(60);

pub struct SensorMemory {
    device: Option<String>,
    saved: Remembered,
    last_log: Instant,
    last_save: Instant,
}

impl Default for SensorMemory {
    fn default() -> Self {
        Self::new()
    }
}

impl SensorMemory {
    pub fn new() -> Self {
        Self {
            device: None,
            saved: Remembered::default(),
            last_log: Instant::now(),
            last_save: Instant::now(),
        }
    }

    /// Hand the tracker what was learned last time. Call after the axis map is settled: a new
    /// map resets the tracker, and what is remembered belongs to one map.
    pub fn restore(&mut self, device: &str, tracker: &mut HeadTracker) {
        let mut remembered = crate::config::load_sensors(device, &tracker.axes());
        // The table's layouts are about the way it says the glasses are mounted, no other.
        let layout = spatiand_hmd::device::by_name(device).and_then(|spec| {
            let imu = crate::AxisMap::from_mounting(spec.sensor_axes?)?;
            if imu != tracker.axes() {
                return None;
            }
            crate::hard_iron::layout(&imu, spec.mag_axes?)
        });
        tracker.set_magnetometer_layout(layout);
        still_good(&mut remembered, layout);
        if let Some(bias) = remembered.gyro_bias {
            tracker.preset_bias(bias);
            log::info!(
                "gyro bias {:+.3} {:+.3} {:+.3} deg/s, from last time",
                bias.x,
                bias.y,
                bias.z
            );
        }
        match remembered.hard_iron {
            Some(fit) => {
                if remembered.on_purpose {
                    tracker.set_measured_hard_iron(fit);
                } else {
                    tracker.set_hard_iron(Some(fit));
                }
                log::info!(
                    "magnetometer: axes {}, own field {:.3} G, from last time — the yaw anchor \
                     runs",
                    fit.axes_summary(),
                    fit.offset.length()
                );
            }
            None if layout.is_some() => log::info!(
                "magnetometer: its own field is found anew at every wearing; the yaw anchor starts \
                 in a minute or two"
            ),
            None => log::info!(
                "magnetometer: its own field is not measured yet, so the yaw anchor waits; \
                 look around, up and down as well as sideways, for a minute or two"
            ),
        }
        self.device = Some(device.to_string());
        self.saved = remembered;
    }

    /// Once a frame. Logs now and then, with the stillest second `wear` has had since, and saves
    /// what changed at most once a minute.
    pub fn tick(&mut self, tracker: &HeadTracker, wear: &mut Wear) {
        if !tracker.has_samples() {
            return;
        }
        if self.last_log.elapsed() >= LOG_EVERY {
            self.last_log = Instant::now();
            log::info!("{}{}", describe(tracker), stillest(wear));
        }
        let Some(device) = self.device.as_deref() else {
            return;
        };
        // At once when it was measured on purpose: nobody should have to do that twice because
        // they took the glasses off within the minute.
        let on_purpose = tracker.hard_iron_on_purpose();
        let new = on_purpose && tracker.hard_iron() != self.saved.hard_iron;
        // Not one that the next wearing finds for itself: see `restore`.
        let firm = tracker
            .firm_hard_iron()
            .filter(|_| on_purpose || !tracker.knows_magnetometer_layout());
        if self.last_save.elapsed() < SAVE_EVERY && !new {
            return;
        }
        self.last_save = Instant::now();
        let now = Remembered {
            gyro_bias: tracker.desk_bias().or(self.saved.gyro_bias),
            hard_iron: firm.or(self.saved.hard_iron),
            on_purpose: if firm.is_some() { on_purpose } else { self.saved.on_purpose },
        };
        if now == self.saved {
            return;
        }
        if now.hard_iron != self.saved.hard_iron {
            if let Some(fit) = now.hard_iron {
                log::info!(
                    "magnetometer measured: axes {}, own field {:+.3} {:+.3} {:+.3} G — the yaw \
                     anchor runs from now on",
                    fit.axes_summary(),
                    fit.offset.x,
                    fit.offset.y,
                    fit.offset.z
                );
            }
        }
        match crate::config::save_sensors(device, &tracker.axes(), &now) {
            Ok(()) => self.saved = now,
            Err(e) => log::warn!("could not remember the sensor calibration: {e}"),
        }
    }
}

/// Drops what was remembered of the magnetometer if it is not to be used.
///
/// Where wear finds it in a minute or two, what wear found another day is not: the magnets do not sit
/// the same from one wearing to the next, and on 2026-12-26 one was measured, and saved, in the
/// buddy's hands, which would have swung the room from the first second of the next session.
fn still_good(remembered: &mut Remembered, layout: Option<Layout>) {
    let (Some(known), Some(fit)) = (layout, remembered.hard_iron) else { return };
    if fit.axes != known || !remembered.on_purpose {
        remembered.hard_iron = None;
        remembered.on_purpose = false;
    }
}

/// One line: the bias, whether the magnetometer is measured, and what the anchor is doing.
fn describe(tracker: &HeadTracker) -> String {
    let bias = tracker.gyro_bias();
    let status = tracker.magnetic_status();
    let fit = match status.fit {
        FitState::Gathering { seconds } => format!("measuring ({seconds:.0} s of samples)"),
        FitState::NarrowView { coverage } => {
            format!("waiting for the head to look up and down too (coverage {coverage:.3})")
        }
        FitState::NoFit { residual_share } => format!(
            "the field makes no sense here ({:.0}% left over) — something magnetic nearby?",
            residual_share * 100.0
        ),
        FitState::Undecided => "cannot yet tell how its axes sit".into(),
        FitState::Fitted {
            fit,
            field,
            residual_share,
            coverage,
            firm,
            ..
        } => format!(
            "{}: axes {}, own field {:.3} G, Earth {:.3} G, {:.0}% left over, coverage \
             {coverage:.3}",
            if firm { "fitted" } else { "fitted for the way the head has faced" },
            fit.axes_summary(),
            fit.offset.length(),
            field,
            residual_share * 100.0
        ),
    };
    let anchor = if status.holding() {
        format!(
            "holding, {:+.1} deg off and {:.1} in doubt, view turned {:+.1} deg since the last recentre",
            status.error_deg, status.doubt_deg, status.turned_deg
        )
    } else if status.hard_iron.is_none() {
        "off until the magnetometer is measured".to_string()
    } else if !status.locked {
        "learning where the field points".to_string()
    } else {
        "paused: the field here differs from where it was learned".to_string()
    };
    // The anchor's trim is said separately from the bias it sits on top of, because they are
    // learned from different things and only one of them is ever remembered. A trim that has
    // pinned itself at its limit is the anchor fighting a reference it should not believe.
    let trim = tracker.mag_trim();
    let trim = if trim.length() < 1e-4 {
        String::new()
    } else {
        format!(
            " (+{:+.3} {:+.3} {:+.3} from the anchor)",
            trim.x, trim.y, trim.z
        )
    };
    format!(
        "tracker: bias {:+.3} {:+.3} {:+.3} deg/s{trim}; magnetometer reads {:.2} G, {fit}; yaw anchor {anchor}",
        bias.x,
        bias.y,
        bias.z,
        tracker.magnetometer_reads()
    )
}

/// How still the glasses were at their stillest since the last line, for telling from the log how far
/// a worn head stays from what counts as lying ([`crate::wear`]).
fn stillest(wear: &mut Wear) -> String {
    let Some(second) = wear.stillest() else { return String::new() };
    format!("; stillest second {:.3} deg/s, {:.2} mg", second.gyro_dps, second.accel_mg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HardIron;
    use glam::DVec3;

    #[test]
    fn the_clock_s_colour_says_what_the_log_says_of_the_anchor() {
        use crate::{AnchorShown, AxisMap, MagneticStatus, TrackerConfig};
        let fit = HardIron { axes: [(1, 1.0), (0, 1.0), (2, -1.0)], offset: DVec3::new(1.0, 2.0, -4.0) };
        let new = HeadTracker::new(AxisMap::IDENTITY, TrackerConfig::default());
        // No reading has come: no compass, whatever else.
        assert_eq!(new.anchor_shown(), AnchorShown::NoCompass);
        let measuring = new.magnetic_status();
        assert_eq!(measuring.shown(true), AnchorShown::NotYet);
        let learning = MagneticStatus { hard_iron: Some(fit), ..measuring };
        assert_eq!(learning.shown(true), AnchorShown::NotYet);
        let paused = MagneticStatus { locked: true, ..learning };
        assert_eq!(paused.shown(true), AnchorShown::NotYet);
        let holding = MagneticStatus { accepted: true, ..paused };
        assert_eq!(holding.shown(true), AnchorShown::Holding);
        assert_eq!(holding.shown(false), AnchorShown::NoCompass);
        // Nor with the reference or the glasses' own field gone, whatever the last reading was.
        assert_eq!(MagneticStatus { locked: false, ..holding }.shown(true), AnchorShown::NotYet);
        assert_eq!(MagneticStatus { hard_iron: None, ..holding }.shown(true), AnchorShown::NotYet);
    }

    #[test]
    fn a_field_measured_in_the_hands_is_not_used_again() {
        let axes = [(1, 1.0), (0, 1.0), (2, -1.0)];
        // What the Deck saved at 21:28:34 on 2026-12-26.
        let deck = Remembered {
            gyro_bias: Some(DVec3::new(0.858, 0.594, -0.766)),
            hard_iron: Some(HardIron { axes, offset: DVec3::new(1.7747, 2.4543, -4.8498) }),
            on_purpose: false,
        };
        let mut now = deck.clone();
        still_good(&mut now, Some(axes));
        assert_eq!(now.hard_iron, None);
        assert_eq!(now.gyro_bias, deck.gyro_bias);
        // Measured on purpose, or where wear may never find it, it is.
        let mut measured = Remembered { on_purpose: true, ..deck.clone() };
        still_good(&mut measured, Some(axes));
        assert_eq!(measured.hard_iron, deck.hard_iron);
        let mut unknown = deck.clone();
        still_good(&mut unknown, None);
        assert_eq!(unknown.hard_iron, deck.hard_iron);
    }
}
