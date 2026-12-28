//! Persisting the axis map.
//!
//! Stored at `$XDG_CONFIG_HOME/spatiand/axes.toml` (falling back to `~/.config`), which on
//! SteamOS lives on `/home` and therefore survives OS updates — the calibration is a
//! per-user, per-device measurement and should not have to be redone because Valve shipped a
//! new image.
//!
//! A stored map from an older convention is **discarded rather than migrated**. Version 1
//! folded signs into a left-handed frame, and silently reinterpreting it would produce a
//! mirrored map, whose symptoms look like filter drift rather than like a bad file.

use std::path::PathBuf;

use crate::axis::AxisMap;

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("spatiand")
}

pub fn axes_path() -> PathBuf {
    config_dir().join("axes.toml")
}

/// Load the stored map, or `None` if there is none, it is unreadable, or it predates the
/// current convention.
pub fn load_axes() -> Option<AxisMap> {
    let path = axes_path();
    let text = std::fs::read_to_string(&path).ok()?;
    match toml::from_str::<AxisMap>(&text) {
        Ok(map) if map.is_usable() => {
            log::info!("loaded axis map from {}: {}", path.display(), map.summary());
            Some(map)
        }
        Ok(map) => {
            log::warn!(
                "discarding {} — stored map is from an older convention (v{}) or malformed",
                path.display(),
                map.version
            );
            None
        }
        Err(e) => {
            log::warn!("could not parse {}: {e}", path.display());
            None
        }
    }
}

pub fn save_axes(map: &AxisMap) -> std::io::Result<PathBuf> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir)?;
    let path = axes_path();
    // Keep the previous map alongside the new one. Both things that write here -- finishing a
    // calibration and the HUD's cycle control -- are one button press, and the cycle control
    // in particular is easy to hit while simply reading the menu. Losing a map that took a
    // measurement to get right, with no way back, is not a reasonable outcome of that.
    if path.exists() {
        let _ = std::fs::copy(&path, dir.join("axes.previous.toml"));
    }
    let text = toml::to_string_pretty(map)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    // Written beside and moved over, so the power going mid-write leaves the old map and
    // not half of the new one.
    let partial = dir.join("axes.toml.partial");
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, &path)?;
    Ok(path)
}

/// What the tracker learned about the sensor itself, worth keeping for next time: the gyro's
/// resting offset and the magnetometer's own field. Both belong to one pair of glasses under
/// one axis map, and are thrown away if either differs.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Remembered {
    pub gyro_bias: Option<glam::DVec3>,
    pub hard_iron: Option<crate::HardIron>,
    /// Whether `hard_iron` was measured on purpose (`crate::compass`), and so is not to be
    /// replaced by what ordinary wear makes of it.
    pub on_purpose: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SensorFile {
    /// Which glasses, by name.
    device: String,
    /// The axis map these were measured under, as `AxisMap::summary` writes it.
    axes: String,
    gyro_bias: Option<[f64; 3]>,
    magnetometer: Option<MagnetometerFile>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct MagnetometerFile {
    /// Which raw axis becomes x, y and z.
    order: [usize; 3],
    signs: [f64; 3],
    /// Gauss.
    offset: [f64; 3],
    /// Left out when it is not so: a file from ordinary wear is then what every build wrote, and
    /// a build from before this passes over it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    on_purpose: bool,
}

pub fn sensors_path() -> PathBuf {
    config_dir().join("sensors.toml")
}

/// The most a gyro's resting offset is, in deg/s on any axis. The XREAL Air's is about one, and the
/// tracker makes no first estimate over two and a half.
const MOST_BIAS_DPS: f64 = 10.0;
/// Past this, in gauss on any axis, the magnetometer reads nothing but its rail, so the glasses' own
/// field is under it.
const MOST_FIELD_GAUSS: f64 = 16.0;

/// Whether each of these is a number, and one that can be so.
fn within(values: [f64; 3], most: f64) -> bool {
    values.iter().all(|v| v.is_finite() && v.abs() <= most)
}

/// What was remembered for these glasses under this map, or nothing.
///
/// **A number that cannot be so is not taken**: TOML has `nan` and `inf`, and a file half gone has
/// anything. An offset that is no number stopped the head from turning the room at all, one of
/// forty degrees a second span it, and neither was ever measured again -- the tracker tells a
/// still head by what is left once the offset is out -- but written back every minute, for every
/// session after.
pub fn load_sensors(device: &str, axes: &AxisMap) -> Remembered {
    load_sensors_from(&sensors_path(), device, axes)
}

fn load_sensors_from(path: &std::path::Path, device: &str, axes: &AxisMap) -> Remembered {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Remembered::default();
    };
    let Ok(file) = toml::from_str::<SensorFile>(&text) else {
        log::warn!("could not parse {}", path.display());
        return Remembered::default();
    };
    if file.device != device || file.axes != axes.summary() {
        log::info!(
            "sensor memory is for {} under {}, not this; starting fresh",
            file.device,
            file.axes
        );
        return Remembered::default();
    }
    let gyro_bias = file.gyro_bias.filter(|b| within(*b, MOST_BIAS_DPS));
    let magnetometer = file.magnetometer.as_ref().filter(|m| within(m.offset, MOST_FIELD_GAUSS));
    if gyro_bias.is_none() && file.gyro_bias.is_some() || magnetometer.is_none() && file.magnetometer.is_some() {
        log::warn!("{} holds numbers that cannot be so; they are measured again", path.display());
    }
    Remembered {
        gyro_bias: gyro_bias.map(glam::DVec3::from_array),
        on_purpose: magnetometer.is_some_and(|m| m.on_purpose),
        hard_iron: magnetometer.and_then(|m| {
            let usable = m.order.iter().all(|a| *a < 3) && m.signs.iter().all(|s| s.abs() == 1.0);
            usable.then(|| crate::HardIron {
                axes: [
                    (m.order[0], m.signs[0]),
                    (m.order[1], m.signs[1]),
                    (m.order[2], m.signs[2]),
                ],
                offset: glam::DVec3::from_array(m.offset),
            })
        }),
    }
}

pub fn save_sensors(device: &str, axes: &AxisMap, remembered: &Remembered) -> std::io::Result<()> {
    save_sensors_to(&sensors_path(), device, axes, remembered)
}

fn save_sensors_to(
    path: &std::path::Path,
    device: &str,
    axes: &AxisMap,
    remembered: &Remembered,
) -> std::io::Result<()> {
    let file = SensorFile {
        device: device.to_string(),
        axes: axes.summary(),
        gyro_bias: remembered.gyro_bias.map(|b| b.to_array()),
        magnetometer: remembered.hard_iron.map(|h| MagnetometerFile {
            order: [h.axes[0].0, h.axes[1].0, h.axes[2].0],
            signs: [h.axes[0].1, h.axes[1].1, h.axes[2].1],
            offset: h.offset.to_array(),
            on_purpose: remembered.on_purpose,
        }),
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = toml::to_string_pretty(&file)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let partial = path.with_extension("toml.partial");
    std::fs::write(&partial, text)?;
    std::fs::rename(partial, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensor_memory_round_trips_and_belongs_to_one_pair_of_glasses() {
        // A path of its own rather than XDG_CONFIG_HOME, which another test changes while
        // this one would be running.
        let dir = std::env::temp_dir().join(format!("spatiand-sensors-{}", std::process::id()));
        let path = dir.join("sensors.toml");
        let remembered = Remembered {
            gyro_bias: Some(glam::DVec3::new(0.85, 0.57, -0.74)),
            hard_iron: Some(crate::HardIron {
                axes: [(1, 1.0), (0, -1.0), (2, 1.0)],
                offset: glam::DVec3::new(0.17, -0.13, 0.12),
            }),
            on_purpose: false,
        };
        save_sensors_to(&path, "XREAL Air", &AxisMap::XREAL_AIR, &remembered).expect("saves");
        assert_eq!(load_sensors_from(&path, "XREAL Air", &AxisMap::XREAL_AIR), remembered);
        assert_eq!(
            load_sensors_from(&path, "XREAL Air 2", &AxisMap::XREAL_AIR),
            Remembered::default(),
            "another pair of glasses has its own sensor"
        );
        assert_eq!(
            load_sensors_from(&path, "XREAL Air", &AxisMap::IDENTITY),
            Remembered::default(),
            "measured under another map, it means nothing"
        );
        let on_purpose = Remembered { on_purpose: true, ..remembered };
        save_sensors_to(&path, "XREAL Air", &AxisMap::XREAL_AIR, &on_purpose).expect("saves");
        assert_eq!(load_sensors_from(&path, "XREAL Air", &AxisMap::XREAL_AIR), on_purpose);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_number_that_cannot_be_so_does_not_stop_the_room() {
        use crate::{HeadTracker, TrackerConfig};
        let dir = std::env::temp_dir().join(format!("spatiand-sensors-bad-{}", std::process::id()));
        let path = dir.join("sensors.toml");
        std::fs::create_dir_all(&dir).unwrap();
        let axes = AxisMap::IDENTITY;
        for bad in ["[nan, 0.5, 0.5]", "[0.5, inf, 0.5]", "[0.5, 0.5, 40.0]"] {
            let text = format!("device = \"XREAL Air\"\naxes = \"{}\"\ngyro_bias = {bad}\n", axes.summary());
            std::fs::write(&path, text).unwrap();
            let remembered = load_sensors_from(&path, "XREAL Air", &axes);
            let mut t = HeadTracker::new(axes, TrackerConfig::default());
            if let Some(bias) = remembered.gyro_bias {
                t.preset_bias(bias);
            }
            // Four seconds at rest with the offset these glasses have, then a turn of 30 degrees.
            let offset = glam::DVec3::new(0.6, -0.9, -0.7);
            for i in 0..5000u64 {
                let turn = if i < 4000 { 0.0 } else { 30.0 };
                t.integrate(&spatiand_hmd::ImuSample {
                    timestamp_ns: (i + 1) * 1_000_000,
                    gyro: offset + glam::DVec3::new(0.0, 0.0, turn),
                    accel: glam::DVec3::Z,
                    mag: glam::DVec3::ZERO,
                    temperature_c: None,
                });
                if i == 3999 {
                    t.recenter();
                }
            }
            let yaw = t.euler_degrees().yaw;
            assert!((yaw - 30.0).abs() < 2.0, "{bad}: turned by {yaw}");
            assert!((t.gyro_bias() - offset).length() < 0.05, "{bad}: and it is measured again");
        }
        // Nor a field of the glasses' own that is none.
        let text = format!(
            "device = \"XREAL Air\"\naxes = \"{}\"\n[magnetometer]\norder = [0, 1, 2]\nsigns = [1.0, 1.0, 1.0]\n\
             offset = [nan, 0.1, 0.1]\non_purpose = true\n",
            axes.summary()
        );
        std::fs::write(&path, text).unwrap();
        assert_eq!(load_sensors_from(&path, "XREAL Air", &axes), Remembered::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_map_with_a_sign_that_is_none_is_not_used() {
        for sign in [f64::NAN, 0.0, 40.0, f64::INFINITY] {
            assert!(!AxisMap { yaw_sign: sign, ..AxisMap::XREAL_AIR }.is_usable(), "{sign}");
        }
        assert!(AxisMap::XREAL_AIR.is_usable() && AxisMap::IDENTITY.is_usable());
    }

    #[test]
    fn round_trips_through_toml() {
        let map = AxisMap {
            version: crate::axis::CURRENT_VERSION,
            yaw_axis: 0,
            yaw_sign: -1.0,
            pitch_axis: 2,
            pitch_sign: 1.0,
            roll_axis: 1,
            roll_sign: -1.0,
        };
        let text = toml::to_string_pretty(&map).unwrap();
        let back: AxisMap = toml::from_str(&text).unwrap();
        assert_eq!(map, back);
    }

    #[test]
    fn saving_keeps_the_previous_map() {
        // The HUD's cycle control is one press away at all times, and a map that took a
        // measurement to establish should survive being stepped past by accident.
        let dir = std::env::temp_dir().join(format!("spatiand-axes-{}", std::process::id()));
        std::env::set_var("XDG_CONFIG_HOME", &dir);
        let first = AxisMap::XREAL_AIR;
        let second = AxisMap::IDENTITY;
        save_axes(&first).expect("first save");
        save_axes(&second).expect("second save");
        let previous = std::fs::read_to_string(config_dir().join("axes.previous.toml"))
            .expect("previous should have been kept");
        let recovered: AxisMap = toml::from_str(&previous).expect("parses");
        assert_eq!(recovered, first);
        let _ = std::fs::remove_dir_all(&dir);
        std::env::remove_var("XDG_CONFIG_HOME");
    }

    #[test]
    fn a_v1_file_is_not_accepted() {
        let text = "version = 1\nyaw_axis = 2\nyaw_sign = 1.0\npitch_axis = 1\n\
                    pitch_sign = 1.0\nroll_axis = 0\nroll_sign = -1.0\n";
        let map: AxisMap = toml::from_str(text).unwrap();
        assert!(
            !map.is_usable(),
            "v1 stored a left-handed convention and must be re-measured, not reinterpreted"
        );
    }
}

/// `axes.toml` and `sensors.toml` as other builds read and write them.
#[cfg(test)]
mod toml_files {
    use super::*;

    /// `testdata/{name}` holds what the toml crate wrote of this before it moved to 1.x. The
    /// machines are updated at different moments and share these files, so what this build
    /// writes must be what the build before it wrote, byte for byte, and read back the same.
    fn written_as_before(name: &str, text: &str) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join(name);
        let before = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(text, before, "{name} is not written as it was");
    }

    #[test]
    fn axis_maps_are_written_and_read_as_before() {
        for (name, map) in [("axes-xreal-air.toml", AxisMap::XREAL_AIR), ("axes-identity.toml", AxisMap::IDENTITY)] {
            let text = toml::to_string_pretty(&map).unwrap();
            written_as_before(name, &text);
            assert_eq!(toml::from_str::<AxisMap>(&text).unwrap(), map, "{name}");
        }
    }

    #[test]
    fn sensor_memory_is_written_and_read_as_before() {
        let dir = std::env::temp_dir().join(format!("spatiand-sensors-toml-{}", std::process::id()));
        let path = dir.join("sensors.toml");
        let remembered = Remembered {
            gyro_bias: Some(glam::DVec3::new(0.0012345678901234, -0.57, 1e-9)),
            hard_iron: Some(crate::HardIron {
                axes: [(1, 1.0), (0, -1.0), (2, 1.0)],
                offset: glam::DVec3::new(0.17, -0.13, 0.12),
            }),
            on_purpose: false,
        };
        save_sensors_to(&path, "XREAL Air", &AxisMap::XREAL_AIR, &remembered).unwrap();
        written_as_before("sensors.toml", &std::fs::read_to_string(&path).unwrap());
        assert_eq!(load_sensors_from(&path, "XREAL Air", &AxisMap::XREAL_AIR), remembered);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
