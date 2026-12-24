//! Whether what the room reads and sets of a machine's sound (`spatiand_audio::devices`) is what `wpctl` says of it: the
//! volume, the mute, the outputs, the microphones, and which are the default ones. For the Deck, in a session of its
//! own with a PipeWire and a WirePlumber that are a test's.
//!
//! **It sets the volume and the mute**, and puts them back. So it runs only where whoever calls it says that the
//! PipeWire in its `XDG_RUNTIME_DIR` is a test's, by naming that very folder:
//!
//! ```text
//! SPATIAND_TEST_PIPEWIRE="$XDG_RUNTIME_DIR" volume-check
//! ```
//!
//! and never where that folder is that of the user's own session (their `systemd` has its sockets in it), or PipeWire is
//! named by other variables. Ends with 0 where all is alike, 1 where something is not, 2 where it does not run.
//!
//! `cargo build --locked --release -p spatiand-audio --features server --example volume-check`

#[cfg(target_os = "linux")]
fn main() {
    let _ = env_logger::try_init();
    if let Err(why) = check::is_a_tests() {
        eprintln!("volume-check: not run: {why}");
        std::process::exit(2);
    }
    std::process::exit(match check::all() {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(why) => {
            eprintln!("volume-check: {why}");
            2
        }
    });
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("volume-check: for Linux alone");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
mod check {
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use spatiand_audio::devices::{devices, Device, Devices, Now};

    const SAYS_SO: &str = "SPATIAND_TEST_PIPEWIRE";

    /// Whether the PipeWire that would be asked is one that the caller says is a test's, and is not the user's own.
    pub fn is_a_tests() -> Result<(), String> {
        let named = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let folder = named("XDG_RUNTIME_DIR").ok_or("there is no XDG_RUNTIME_DIR")?;
        let said = named(SAYS_SO).ok_or(format!("it sets the volume, and {SAYS_SO} does not say that the PipeWire in {folder} is a test's"))?;
        let real = |path: &str| Path::new(path).canonicalize().map_err(|e| format!("{path}: {e}"));
        let folder = real(&folder)?;
        if real(&said)? != folder {
            return Err(format!("{SAYS_SO} is {said}, and XDG_RUNTIME_DIR another folder"));
        }
        if let Some(name) = ["PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR"].into_iter().find(|name| named(name).is_some()) {
            return Err(format!("{name} is set, and names another PipeWire than the folder's"));
        }
        // By what is in it, not by its name: a sealed session may have its own at `/run/user/<uid>`.
        if folder.join("systemd").exists() {
            return Err(format!("{} is that of the user's own session", folder.display()));
        }
        match folder.join("pipewire-0").exists() {
            true => Ok(()),
            false => Err(format!("there is no PipeWire in {}", folder.display())),
        }
    }

    fn wpctl(asks: &[&str]) -> Result<String, String> {
        let said = Command::new("wpctl").args(asks).output().map_err(|e| format!("wpctl: {e}"))?;
        Ok(String::from_utf8_lossy(&said.stdout).trim().to_string())
    }

    /// `Volume: 0.40 [MUTED]`.
    fn volume_of(said: &str) -> Option<(f32, bool)> {
        let mut words = said.strip_prefix("Volume: ")?.split(' ');
        Some((words.next()?.parse().ok()?, words.next() == Some("[MUTED]")))
    }

    /// The numbers under `Sinks:` or `Sources:` in what `wpctl status` says of the sound, and the one with the star.
    fn listed(status: &str, heading: &str) -> (Vec<u32>, Option<u32>) {
        let sound = status.lines().skip_while(|line| *line != "Audio").skip(1).take_while(|line| line.starts_with(' '));
        let these = sound.skip_while(|line| !line.ends_with(heading)).skip(1).take_while(|line| !line.ends_with(':'));
        let (mut all, mut default) = (Vec::new(), None);
        for line in these {
            let line = line.trim_start_matches([' ', '│', '├', '└', '─']);
            let (star, line) = line.strip_prefix('*').map_or((false, line), |line| (true, line.trim_start()));
            let Some(id) = line.split_once('.').and_then(|(id, _)| id.parse().ok()) else { continue };
            all.push(id);
            if star {
                default = Some(id);
            }
        }
        all.sort();
        (all, default)
    }

    fn numbers(devices: &[Device]) -> (Vec<u32>, Option<u32>) {
        let mut all: Vec<u32> = devices.iter().map(|device| device.id).collect();
        all.sort();
        (all, devices.iter().find(|device| device.is_default).map(|device| device.id))
    }

    fn alike(ours: Option<(f32, bool)>, theirs: Option<(f32, bool)>) -> bool {
        // It says hundredths.
        matches!((ours, theirs), (Some(ours), Some(theirs)) if (ours.0 - theirs.0).abs() < 0.0051 && ours.1 == theirs.1) || (ours.is_none() && theirs.is_none())
    }

    /// Once both say the same, or after two seconds: each is told of a change by itself.
    fn both(what: &str, asks: &dyn Fn() -> Result<(String, String, bool), String>) -> Result<bool, String> {
        let end = Instant::now() + Duration::from_secs(2);
        loop {
            let (ours, theirs, alike) = asks()?;
            if alike || Instant::now() > end {
                println!("{}  {what}\n        room   {ours}\n        wpctl  {theirs}", if alike { "ok  " } else { "FAIL" });
                return Ok(alike);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn volume(devices: &Devices, what: &str, wanted: Option<(f32, bool)>) -> Result<bool, String> {
        both(what, &|| {
            let (ours, said) = (devices.now().volume, wpctl(&["get-volume", "@DEFAULT_AUDIO_SINK@"])?);
            let is = alike(ours, volume_of(&said)) && wanted.is_none_or(|wanted| alike(ours, Some(wanted)));
            Ok((format!("{ours:?}"), said, is))
        })
    }

    fn list(devices: &Devices, what: &str, heading: &str, of: fn(&Now) -> &[Device]) -> Result<bool, String> {
        both(what, &|| {
            let (now, status) = (devices.now(), wpctl(&["status"])?);
            let (ours, theirs) = (numbers(of(&now)), listed(&status, heading));
            let names: Vec<String> = of(&now).iter().map(|device| format!("{}{}. {}", if device.is_default { "*" } else { "" }, device.id, device.name)).collect();
            Ok((names.join(", "), format!("{:?}, the default {:?}", theirs.0, theirs.1), ours == theirs))
        })
    }

    pub fn all() -> Result<bool, String> {
        let devices = devices().ok_or("there is no thread for it")?;
        let end = Instant::now() + Duration::from_secs(5);
        while devices.now().volume.is_none() {
            if Instant::now() > end {
                return Err(format!("no volume of an output is told in five seconds: {:?}", devices.now()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut is = volume(devices, "the volume, as it is", None)?;
        is &= list(devices, "the outputs", "Sinks:", |now| &now.outputs)?;
        is &= list(devices, "the microphones", "Sources:", |now| &now.inputs)?;
        let (before, muted) = devices.now().volume.ok_or("the output has gone")?;
        for wanted in [0.37, 0.62] {
            devices.set_volume(wanted);
            is &= volume(devices, &format!("set to {wanted} by the room"), Some((wanted, muted)))?;
        }
        devices.set_muted(!muted);
        is &= volume(devices, "muted, or not, by the room", Some((0.62, !muted)))?;
        wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", "0.25"])?;
        wpctl(&["set-mute", "@DEFAULT_AUDIO_SINK@", if muted { "1" } else { "0" }])?;
        is &= volume(devices, "set to 0.25 by wpctl, and the mute put back", Some((0.25, muted)))?;
        devices.set_volume(before);
        is &= volume(devices, "as it was", Some((before, muted)))?;
        Ok(is)
    }
}
