//! The sound a key makes.
//!
//! Neither keyboard has any travel. In the world you press a key by pointing a ray at it from
//! two metres away; on the panel you press it through a sheet of glass with a thumb that is
//! covering the thing it just pressed. In both cases the only confirmation is visual, and in
//! both cases you are looking at what you are typing *into* rather than at the keyboard. A
//! click is the one confirmation that reaches you where you are actually looking, which is why
//! it is on by default — and why it is a buddy's choice rather than a constant, since a sound
//! on every keystroke is also the fastest way to make a quiet room unpleasant.
//!
//! ## How it is played
//!
//! It goes into the engine (`spatiand_audio::server::cue`) as every short sound of the session's own does, on
//! every platform. On Linux that is a stream of the room's own into the default output, which is the device the
//! sidecar's own picker sets: PipeWire asks for the next of it with every cycle, so a click is played whole with the
//! next, and nothing here has to write silence between two of them, nor to keep time.
//!
//! **An output that sleeps takes some tens of milliseconds to wake**, and a click that arrives so late after the
//! key does not read as confirmation, it reads as an echo. An output that never sleeps costs power for a session that
//! may go hours without anyone typing. So the shell says when a keyboard is actually up ([`Clicks::wanted`]), and only
//! then is it kept awake -- warm for every key of the burst it exists to serve, and let go the moment the keyboard is
//! put away.
//!
//! (Until 2026-12-24 this was a `pw-cat` on Linux, kept while a keyboard was up and fed by a thread of its own that woke
//! two hundred times a second, silence where there was no click: a stream that is given nothing between two presses
//! lost two of twelve.)

use std::time::Duration;

/// Sample rate of the waveform, which is the engine's.
pub const RATE: u32 = 48_000;

/// How long the click lasts. Long enough to have a body, short enough that holding a key down
/// at any plausible repeat rate never overlaps itself.
const LENGTH: Duration = Duration::from_micros(9_000);

/// Peak amplitude, as a fraction of full scale.
///
/// Quiet on purpose. This plays on every keystroke and mixes with whatever the buddy is
/// actually listening to; a click loud enough to be impressive on its own is one that has to
/// be turned off within a minute.
const PEAK: f32 = 0.22;

/// The click, as mono samples at [`RATE`].
///
/// Synthesised rather than shipped as a file: it is nine milliseconds of sound, the generator
/// is shorter than the asset would be, and an asset is one more thing that can fail to install.
///
/// Three parts, which is what a real key is. A noise burst that decays almost immediately is
/// the strike itself — the broadband transient the ear localises and reads as *contact*. Two
/// damped sines under it are the body: without them the strike alone is a tick of static that
/// sounds like a fault in the audio path rather than like something being pressed.
pub fn waveform() -> Vec<i16> {
    let n = (LENGTH.as_secs_f32() * RATE as f32) as usize;
    // A fixed seed, so the click is the same sound every time. Fresh noise per press shimmers,
    // and a keyboard whose keys each sound slightly different reads as broken rather than as
    // organic.
    let mut rng: u32 = 0x1357_9BDF;
    let mut noise = || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        (rng as f32 / u32::MAX as f32) * 2.0 - 1.0
    };

    let mut raw = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let strike = noise() * (-t / 0.0009).exp();
        let body = (std::f32::consts::TAU * 2_200.0 * t).sin() * (-t / 0.0022).exp();
        let ring = (std::f32::consts::TAU * 5_200.0 * t).sin() * (-t / 0.0011).exp();
        let mut s = 0.55 * strike + 0.35 * body + 0.18 * ring;
        // Both ends have to reach exactly zero, and for the same reason: this is written into
        // a stream that is silence on either side of it, and a waveform that starts or stops
        // on a non-zero sample puts a step there. A step *is* a click — so a sound whose whole
        // job is to be one click would arrive as three, and the two spurious ones are the
        // brittle digital ticks that make an audio path sound broken.
        //
        // The attack ramp is four samples, about eighty microseconds. Far too short for the
        // ear to hear as a slope, which is the point: it removes the discontinuity without
        // softening the transient that makes this read as contact rather than as a tone.
        let attack = 4.0;
        if (i as f32) < attack {
            s *= 0.5 - 0.5 * (std::f32::consts::PI * i as f32 / attack).cos();
        }
        // The tail is a millisecond, because the exponential envelopes decay towards zero
        // without ever arriving.
        let tail = 0.001 * RATE as f32;
        let left = (n - 1 - i) as f32;
        if left < tail {
            s *= 0.5 - 0.5 * (std::f32::consts::PI * left / tail).cos();
        }
        raw.push(s);
    }

    // Normalise to a known peak so the level is a decision rather than an accident of how the
    // three parts happened to line up.
    let peak = raw.iter().fold(0.0f32, |m, s| m.max(s.abs())).max(1e-6);
    let gain = PEAK / peak;
    raw.iter()
        .map(|s| (s * gain * i16::MAX as f32).round() as i16)
        .collect()
}

/// A handle the render loop can click with, cheaply and without ever blocking.
pub struct Clicks {
    pcm: Vec<i16>,
    /// The last thing [`Clicks::wanted`] was told, so that being told it every frame costs
    /// nothing. A `Cell` because this is the render loop's own handle and never leaves it.
    wanted: std::cell::Cell<bool>,
}

impl Default for Clicks {
    fn default() -> Self {
        Self::new()
    }
}

impl Clicks {
    pub fn new() -> Self {
        Self { pcm: waveform(), wanted: std::cell::Cell::new(false) }
    }

    /// Make the sound. Never blocks and never fails: where there is no output, nobody hears it.
    pub fn play(&self) {
        spatiand_audio::server::cue(&self.pcm);
    }

    /// Say whether a keyboard is up, and so whether the output should be kept awake.
    ///
    /// Called every frame; only a change is handed on. Passing `false` is what lets it sleep —
    /// there is no separate way to say so, because two ways to say the same thing is how they
    /// come to disagree.
    pub fn wanted(&self, wanted: bool) {
        if self.wanted.replace(wanted) != wanted {
            spatiand_audio::server::cues_wanted(wanted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_click_is_short_enough_to_keep_up_with_typing() {
        // Held keys repeat at about 30 a second once the delay is past. A click longer than
        // that interval overlaps itself into a buzz.
        let samples = waveform().len();
        let seconds = samples as f32 / RATE as f32;
        assert!(seconds < 1.0 / 30.0, "the click is {seconds}s long");
        assert!(
            seconds > 0.004,
            "the click is {seconds}s long — too short to hear as a click"
        );
    }

    #[test]
    fn it_starts_and_ends_at_silence() {
        // Not fussiness. A stream that begins or ends on a non-zero sample puts a step into the
        // audio, which is itself a click -- so the sound would be bracketed by two spurious
        // ones, and the whole thing reads as a fault in the audio path.
        let w = waveform();
        assert_eq!(*w.last().unwrap(), 0, "the click ends on a step");
        assert_eq!(w[0], 0, "the click starts on a step");
        // The attack is still abrupt: nothing is allowed to soften it into a fade-in, which is
        // the difference between a key being pressed and a tone being played.
        let attack = w
            .iter()
            .position(|s| s.unsigned_abs() as f32 > 0.5 * i16::MAX as f32 * PEAK);
        assert!(
            attack.is_some_and(|n| n < (0.0005 * RATE as f32) as usize),
            "the click takes too long to get loud: {attack:?}"
        );
    }

    #[test]
    fn it_is_quiet_enough_to_live_under_something_else() {
        // This plays on every keystroke, over whatever the buddy is listening to.
        let peak = waveform().iter().map(|s| s.unsigned_abs()).max().unwrap();
        let fraction = peak as f32 / i16::MAX as f32;
        assert!(
            (PEAK - fraction).abs() < 0.01,
            "peak is {fraction}, wanted {PEAK}"
        );
    }

    #[test]
    fn it_is_the_same_sound_every_time() {
        // Fresh noise per press would make every key sound slightly different, which reads as
        // a fault rather than as character.
        assert_eq!(waveform(), waveform());
    }

    #[test]
    fn it_has_a_strike_and_a_body_rather_than_being_one_or_the_other() {
        // The first half-millisecond is the transient; what follows is the part that makes it
        // sound like a key rather than like static. Losing either is a real regression and
        // neither is visible in a length or a peak.
        let w = waveform();
        let split = (0.0005 * RATE as f32) as usize;
        let strike: i64 = w[..split].iter().map(|s| (*s as i64).abs()).sum();
        let body: i64 = w[split..].iter().map(|s| (*s as i64).abs()).sum();
        assert!(strike > 0 && body > 0, "strike {strike}, body {body}");
        // The body is longer, so it carries more total energy; the strike is louder per sample.
        let strike_rms = strike / split as i64;
        let body_rms = body / (w.len() - split) as i64;
        assert!(strike_rms > body_rms, "the strike is not the loud part");
    }
}

#[cfg(test)]
mod hardware {
    //! Play the click on a real machine, for ears rather than for assertions.
    //!
    //! Ignored by default, because it needs a live sound server: run it with
    //! `cargo test --bin spatiand -- --ignored audible_on_this_machine`. Everything above tests
    //! the *shape* of the waveform, which is what regressions show up in; whether it is a
    //! pleasant sound is not something an assertion can settle.
    //!
    //! Run it **on the host**, not inside the build container, which has no PipeWire: in there
    //! this passes while playing nothing at all.
    use super::*;

    #[test]
    #[ignore]
    fn audible_on_this_machine() {
        let clicks = Clicks::new();
        // As with a keyboard that is up.
        clicks.wanted(true);
        std::thread::sleep(Duration::from_millis(400));
        for _ in 0..6 {
            clicks.play();
            std::thread::sleep(Duration::from_millis(300));
        }
        // Give the last one time to be heard.
        std::thread::sleep(Duration::from_millis(500));
    }
}
