//! How Spati stands and moves, and what its loose cubes make: one animation for each thing the
//! assistant may be doing, by the names the room looks for (`idle`, `listening`, `hearing`,
//! `thinking`, `talking`, ...; for the kinds of work it has a picture for, `search`, `music`,
//! `weather`), and a few moves it is asked for by name (`wave`, `dance`, `jump`, ...).
//!
//! Each is a function of time: how the body holds itself ([`Stance`], its hands and feet put
//! where they are to be and its arms and legs bent to reach there), how open the corner of its
//! head is, and which cubes float about it. Those are the loose cubes' own: the ones of the
//! corner go home while there is a shape, the head whole, and the ones hidden inside them come
//! out and are the shape. The room blends from one animation to the next, each cube flying from
//! where it was to where it is to be: that is all there is to one shape turning into another.

use std::f32::consts::{PI, TAU};

use glam::{Mat3, Quat, Vec3};
use serde_json::{json, Value};

use super::shape::{across, Cube, Dice, Round};
use super::{at, Being, Data, ARMS, BONES, CHEST, HEAD, HEAD_BONE, HIDDEN, HIPS, LEGS, SPINE};

/// Up from the figure's middle line a hand hangs at ease, its left one's place.
const AT_EASE: Vec3 = Vec3::new(0.226, 0.160, 0.045);
/// How far a hand's middle is past its wrist.
const HAND: f32 = 0.043;

/// How it holds itself at one moment.
#[derive(Clone, Copy)]
struct Stance {
    /// The hips moved from where they stand, and the whole of it turned.
    hips: Vec3,
    turn: Quat,
    /// The spine, the chest and the head, each on the one below.
    spine: Quat,
    chest: Quat,
    head: Quat,
    /// Where the middle of each hand is, its left first, as if its chest were at rest -- they
    /// move with it -- and which way that elbow goes.
    hands: [Vec3; 2],
    elbows: [Vec3; 2],
    /// Each foot moved from where it stands, and turned.
    feet: [Vec3; 2],
    steps: [Quat; 2],
    /// Its shoulders, up.
    shrug: f32,
}

/// Its own right of a place on its left.
fn mirror(v: Vec3) -> Vec3 {
    v * Vec3::new(-1.0, 1.0, 1.0)
}

/// Turned by degrees: bowed forwards, turned to its left, leaned to its left.
fn bent(nod: f32, turn: f32, lean: f32) -> Quat {
    Quat::from_rotation_y(turn.to_radians()) * Quat::from_rotation_z(-lean.to_radians()) * Quat::from_rotation_x(nod.to_radians())
}

impl Stance {
    fn easy() -> Stance {
        Stance {
            hips: Vec3::ZERO,
            turn: Quat::IDENTITY,
            spine: Quat::IDENTITY,
            chest: Quat::IDENTITY,
            head: Quat::IDENTITY,
            hands: [AT_EASE, mirror(AT_EASE)],
            elbows: [Vec3::new(1.0, 0.1, -0.3), Vec3::new(-1.0, 0.1, -0.3)],
            feet: [Vec3::ZERO; 2],
            steps: [Quat::IDENTITY; 2],
            shrug: 0.0,
        }
    }

    /// Where each bone is and how it is turned, in the figure's frame.
    fn bones(&self) -> Vec<(Vec3, Quat)> {
        let mut b: Vec<(Vec3, Quat)> = (0..BONES.len()).map(|k| (at(k), Quat::IDENTITY)).collect();
        b[HIPS] = (at(HIPS) + self.hips, self.turn);
        // Up the spine, each where the one below puts it.
        let on = |b: &[(Vec3, Quat)], k: usize, own: Quat| {
            let (p, q) = b[BONES[k].1.expect("a bone on another")];
            (p + q * (at(k) - at(BONES[k].1.unwrap_or(HIPS))), (q * own).normalize())
        };
        b[SPINE] = on(&b, SPINE, self.spine);
        b[CHEST] = on(&b, CHEST, self.chest);
        b[CHEST + 1] = on(&b, CHEST + 1, Quat::IDENTITY);
        b[HEAD_BONE] = on(&b, HEAD_BONE, self.head);
        for (side, s) in [1.0f32, -1.0].into_iter().enumerate() {
            let arm = ARMS[side];
            b[arm - 1] = on(&b, arm - 1, Quat::from_rotation_z(self.shrug * s));
            b[arm] = on(&b, arm, Quat::IDENTITY);
            let (chest, turned) = b[CHEST];
            let hand = chest + turned * (self.hands[side] - at(CHEST));
            limb(&mut b, [arm, arm + 1, arm + 2], hand, HAND, turned * self.elbows[side]);
            b[arm + 2].1 = b[arm + 1].1;
            let leg = LEGS[side];
            b[leg] = on(&b, leg, Quat::IDENTITY);
            let foot = at(leg + 2) + self.feet[side];
            // Its knee goes to the front of where it faces, a little out.
            let knee = self.turn * Vec3::new(0.25 * s, 0.0, 1.0);
            limb(&mut b, [leg, leg + 1, leg + 2], foot, 0.0, knee);
            b[leg + 2] = (foot.lerp(b[leg + 2].0, 0.0), self.steps[side]);
        }
        b
    }
}

/// Bend a limb of two bones so that the point `past` its end reaches `to`, or as near as it goes,
/// its middle joint out towards `way`.
fn limb(b: &mut [(Vec3, Quat)], [upper, lower, end]: [usize; 3], to: Vec3, past: f32, way: Vec3) {
    let (rest_u, rest_l) = (at(lower) - at(upper), at(end) - at(lower));
    let (u, l) = (rest_u.length(), rest_l.length() + past);
    let (root, turned) = b[upper];
    let d = to - root;
    let long = d.length().clamp((u - l).abs() + 1e-3, u + l - 1e-3);
    let dir = d.normalize_or(Vec3::NEG_Y);
    let along = (u * u + long * long - l * l) / (2.0 * long);
    let aside = (way - dir * way.dot(dir)).normalize_or(dir.any_orthonormal_vector());
    let joint = dir * along + aside * (u * u - along * along).max(0.0).sqrt();
    let on = |from: Vec3, to: Vec3, q: Quat| (Quat::from_rotation_arc((q * from).normalize(), to.normalize_or(Vec3::NEG_Y)) * q).normalize();
    let q_upper = on(rest_u, joint, turned);
    let q_lower = on(rest_l, dir * long - joint, q_upper);
    b[upper].1 = q_upper;
    b[lower] = (root + q_upper * rest_u, q_lower);
    b[end].0 = b[lower].0 + q_lower * rest_l;
}

/// Its loose cubes at one moment.
struct Around {
    /// How far the corner's cubes are out of the head: 1 as at rest, 0 the head whole, more for
    /// a burst of joy.
    open: f32,
    /// How much they stir, of the usual.
    stir: f32,
    /// The shape in the air, each cube with where between the mark's colours it is: the same
    /// number of them, in the same order, all through an animation.
    shape: Vec<(Cube, f32)>,
}

impl Around {
    fn open(open: f32, stir: f32) -> Around {
        Around { open, stir, shape: Vec::new() }
    }

    fn shape(shape: Vec<(Cube, f32)>) -> Around {
        Around { open: 0.0, stir: 0.0, shape }
    }
}

/// An animation: its name, how long it is, how often it is looked at, and what it is at a time.
struct Act {
    name: &'static str,
    long: f32,
    rate: f32,
    /// The face it is done with, when it has one of its own.
    face: Option<&'static str>,
    at: fn(f32) -> (Stance, Around),
}

/// Hearing, the ear is as open as the voice is loud: with none, it is as it is `attentive`
/// (`Figure::quiet`). The two are made of the same cubes, each where it is in the other.
const HEARD: (&str, &str) = ("hearing", "attentive");

const ACTS: &[Act] = &[
    Act { name: "idle", long: 10.0, rate: 8.0, face: None, at: idle },
    Act { name: "listening", long: 12.0, rate: 10.0, face: None, at: listening },
    Act { name: "attentive", long: 6.0, rate: 10.0, face: None, at: attentive },
    Act { name: "hearing", long: 3.0, rate: 15.0, face: None, at: hearing },
    Act { name: "transcribing", long: 1.6, rate: 30.0, face: None, at: transcribing },
    Act { name: "thinking", long: 1.5, rate: 30.0, face: None, at: thinking },
    Act { name: "pondering", long: 6.0, rate: 15.0, face: None, at: pondering },
    Act { name: "working", long: 6.0, rate: 15.0, face: None, at: working },
    Act { name: "talking", long: 6.0, rate: 15.0, face: None, at: talking },
    Act { name: "happy", long: 2.4, rate: 30.0, face: Some("happy"), at: happy },
    Act { name: "search", long: 4.0, rate: 15.0, face: None, at: search },
    Act { name: "music", long: 8.0, rate: 24.0, face: Some("happy"), at: music },
    Act { name: "weather", long: 4.0, rate: WEATHER_RATE, face: None, at: weather },
    Act { name: "wave", long: 2.0, rate: 30.0, face: None, at: wave },
    Act { name: "dance", long: 8.0, rate: 24.0, face: Some("happy"), at: dance },
    Act { name: "jump", long: 1.3, rate: 30.0, face: Some("happy"), at: jump },
    Act { name: "cheer", long: 1.8, rate: 30.0, face: Some("happy"), at: cheer },
    Act { name: "clap", long: 1.8, rate: 30.0, face: Some("happy"), at: clap },
    Act { name: "spin", long: 1.3, rate: 30.0, face: Some("happy"), at: spin },
    Act { name: "nod", long: 1.3, rate: 30.0, face: None, at: nod },
    Act { name: "shake_head", long: 1.5, rate: 30.0, face: None, at: shake },
    Act { name: "bow", long: 2.4, rate: 24.0, face: None, at: bow },
    Act { name: "shrug", long: 1.8, rate: 24.0, face: None, at: shrug },
];

/// A sway `times` in the animation's `long`, from `turn` (0 to 1) of it on: -1 to 1.
fn sway(t: f32, long: f32, times: f32, turn: f32) -> f32 {
    (TAU * (t / long * times + turn)).sin()
}

/// From 0 to 1 as `t` goes from `a` to `b`, setting off and arriving gently.
fn soft(t: f32, a: f32, b: f32) -> f32 {
    let k = ((t - a) / (b - a)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

/// Up from 0 to 1 over `a..b`, there until `c`, and back over `c..d`.
fn there_and_back(t: f32, a: f32, b: f32, c: f32, d: f32) -> f32 {
    soft(t, a, b) * (1.0 - soft(t, c, d))
}

// ---- What the assistant is doing ----

/// Not listening: it dozes, its loose cubes drawn in.
fn idle(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let breath = sway(t, 10.0, 2.0, 0.0);
    s.hips = Vec3::new(0.0, -0.006 + 0.0025 * breath, 0.0);
    s.chest = bent(2.0 - 0.8 * breath, 0.0, 0.0);
    s.head = bent(9.0 + 1.6 * sway(t, 10.0, 2.0, -0.1), 0.0, -3.0 + 1.5 * sway(t, 10.0, 1.0, 0.0));
    for (i, k) in [1.0, -1.0].into_iter().enumerate() {
        s.hands[i] += Vec3::new(-0.010 * k, -0.004 + 0.003 * breath, -0.010);
    }
    (s, Around::open(0.45, 0.5))
}

/// Listening for its name: at ease, breathing, looking about it now and then.
fn listening(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let breath = sway(t, 12.0, 3.0, 0.0);
    let left = there_and_back(t, 2.2, 2.9, 4.3, 5.1);
    let right = there_and_back(t, 7.4, 8.1, 9.6, 10.5);
    s.hips = Vec3::new(0.007 * sway(t, 12.0, 1.0, 0.1), -0.003 + 0.0025 * breath, 0.0);
    s.spine = bent(0.0, 0.0, -1.2 * sway(t, 12.0, 1.0, 0.1));
    s.chest = bent(-0.8 * breath, 3.0 * (left - right), 0.0);
    s.head = bent(1.0 - 2.0 * left + 1.2 * sway(t, 12.0, 3.0, -0.12), 13.0 * left - 11.0 * right, -4.0 + 3.0 * left - 2.0 * right);
    for (i, k) in [1.0, -1.0].into_iter().enumerate() {
        s.hands[i] += Vec3::new(0.003 * k * breath, 0.003 * breath, 0.007 * sway(t, 12.0, 2.0, 0.25 * k));
    }
    (s, Around::open(1.0, 1.0))
}

/// In a conversation, waiting for more: it leans in, its ear out and half open.
fn attentive(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let breath = sway(t, 6.0, 2.0, 0.0);
    s.hips = Vec3::new(0.0, -0.004 + 0.0025 * breath, 0.004);
    s.spine = bent(3.0, 0.0, 0.0);
    s.chest = bent(2.0 - 0.8 * breath, 4.0, 0.0);
    s.head = bent(-1.0 + 1.0 * sway(t, 6.0, 2.0, -0.1), 3.0, -5.0 + 1.5 * sway(t, 6.0, 1.0, 0.0));
    s.hands = [Vec3::new(0.205, 0.178, 0.092), Vec3::new(-0.205, 0.178, 0.092)];
    let b = s.bones();
    (s, Around::shape(ear(&b, 0.62, |ring| 0.025 * sway(t, 6.0, 2.0, -0.12 * ring as f32))))
}

/// Hearing the buddy: its ear open wide, a hand up behind it.
fn hearing(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    s.hips = Vec3::new(0.0, -0.004, 0.006);
    s.spine = bent(3.0, 0.0, 0.0);
    s.chest = bent(2.0, 5.0, 0.0);
    s.head = bent(0.5 * sway(t, 3.0, 1.0, 0.0), 4.0, -7.0 + 1.2 * sway(t, 3.0, 1.0, 0.25));
    s.hands[0] = Vec3::new(0.322, 0.495, 0.120) + Vec3::Y * 0.004 * sway(t, 3.0, 2.0, 0.0);
    s.hands[1] = Vec3::new(-0.205, 0.178, 0.085);
    let b = s.bones();
    (s, Around::shape(ear(&b, 1.0, |ring| 0.055 * sway(t, 3.0, 3.0, -0.13 * ring as f32))))
}

/// What they said is being written down: lines of it, cube by cube, over its head.
fn transcribing(t: f32) -> (Stance, Around) {
    let long = 1.6;
    let mut s = Stance::easy();
    s.spine = bent(2.0, 0.0, 0.0);
    // Its eyes along the lines, and a hand that writes them.
    let along = (t / long * 3.0).fract();
    s.head = bent(-4.0, 7.0 * (along * 2.0 - 1.0) * soft(along, 0.0, 0.1), 2.0);
    s.hands[0] = Vec3::new(0.150 + 0.030 * along + 0.006 * sway(t, long, 12.0, 0.0), 0.285 + 0.008 * sway(t, long, 12.0, 0.25), 0.185);
    s.hands[1] = Vec3::new(-0.150, 0.240, 0.160);
    let mut lines = Vec::new();
    let rows = [6usize, 6, 4];
    let all = rows.iter().sum::<usize>() as f32;
    let mut k = 0;
    for (j, row) in rows.into_iter().enumerate() {
        for i in 0..row {
            let from = 0.06 + 0.72 * k as f32 / all;
            // Each in its turn, and all gone together.
            let size = soft(t / long, from, from + 0.07) * (1.0 - soft(t / long, 0.90, 1.0));
            let p = Vec3::new((i as f32 - 2.5) * 0.058, 1.030 - 0.058 * j as f32, 0.030);
            lines.push(floating(p, 0.044 * size.max(HIDDEN), Quat::from_rotation_y(0.1)));
            k += 1;
        }
    }
    (s, Around::shape(lines))
}

/// A quick thought: three cubes hopping over its head, a hand at its chin, looking up.
fn thinking(t: f32) -> (Stance, Around) {
    let long = 1.5;
    let mut s = Stance::easy();
    s.hips = Vec3::new(0.0, -0.003, 0.0);
    s.chest = bent(0.0, 4.0, 0.0);
    s.head = bent(-4.0, -4.0, 6.0 + 1.0 * sway(t, long, 1.0, 0.0));
    s.hands[0] = Vec3::new(0.118, 0.452 + 0.003 * sway(t, long, 2.0, 0.0), 0.205);
    s.elbows[0] = Vec3::new(1.0, -0.6, 0.2);
    (s, Around::shape(hopping(t, long, 1.0)))
}

/// Three cubes over its head, each hopping in its turn.
fn hopping(t: f32, long: f32, high: f32) -> Vec<(Cube, f32)> {
    [(-0.110, 0.925, 0.2), (0.0, 0.955, -0.15), (0.110, 0.930, 0.3)]
        .into_iter()
        .enumerate()
        .map(|(i, (x, y, turned))| {
            let k = (t / long - i as f32 * 0.22).rem_euclid(1.0);
            let hop = if k < 0.46 { (PI * k / 0.46).sin() } else { 0.0 };
            // A quarter turn with each hop: the cube looks the same after it.
            let turn = Quat::from_rotation_y(turned) * Quat::from_rotation_z(-PI * 0.5 * soft(k, 0.02, 0.44));
            floating(Vec3::new(x, y + 0.085 * hop * high, 0.0), 0.066, turn)
        })
        .collect()
}

/// A long thought, the larger model's: a ring of cubes going round over its head, slowly.
fn pondering(t: f32) -> (Stance, Around) {
    let long = 6.0;
    let mut s = Stance::easy();
    s.hips = Vec3::new(0.004 * sway(t, long, 1.0, 0.0), -0.003 + 0.002 * sway(t, long, 2.0, 0.0), 0.0);
    s.chest = bent(-2.0, 3.0, 0.0);
    s.head = bent(-7.0 + 1.0 * sway(t, long, 2.0, 0.0), -6.0 + 3.0 * sway(t, long, 1.0, 0.0), 5.0 + 2.0 * sway(t, long, 1.0, 0.3));
    // One hand at its chin, the other under that elbow.
    s.hands = [Vec3::new(0.112, 0.446 + 0.004 * sway(t, long, 2.0, 0.2), 0.205), Vec3::new(-0.030, 0.290, 0.185)];
    s.elbows[0] = Vec3::new(1.0, -0.7, 0.2);
    const N: usize = 12;
    let ring = (0..N)
        .map(|i| {
            let k = i as f32 / N as f32;
            // Two turns in the animation; a large one at its head, smaller and smaller after it.
            let a = TAU * (k - 2.0 * t / long);
            let p = Vec3::new(0.105 * a.sin(), 1.010 + 0.105 * a.cos(), 0.0);
            floating(p, 0.020 + 0.034 * (1.0 - k), Quat::from_rotation_z(-a))
        })
        .collect();
    (s, Around::shape(ring))
}

/// Doing something in the room: its hands at work, a wheel turning over its head.
fn working(t: f32) -> (Stance, Around) {
    let long = 6.0;
    let mut s = Stance::easy();
    s.hips = Vec3::new(0.0, -0.004, 0.004);
    s.spine = bent(4.0, 0.0, 0.0);
    s.head = bent(5.0 + 1.0 * sway(t, long, 3.0, 0.0), 4.0 * sway(t, long, 1.0, 0.0), -2.0);
    // Typing: each hand in its turn, quickly, with a rest in every two seconds.
    let busy = there_and_back((t / 2.0).fract(), 0.0, 0.08, 0.70, 0.80);
    for (i, k) in [1.0f32, -1.0].into_iter().enumerate() {
        let tap = sway(t, long, 24.0, if i == 0 { 0.0 } else { 0.5 });
        s.hands[i] = Vec3::new((0.105 + 0.012 * sway(t, long, 5.0, 0.3 * k)) * k, 0.262 + 0.016 * tap * busy, 0.205);
    }
    let mut wheel = Vec::new();
    for (n, r, size) in [(10usize, 0.066, 0.044), (8, 0.113, 0.046)] {
        for i in 0..n {
            let a = TAU * (i as f32 / n as f32 - t / long);
            wheel.push(floating(Vec3::new(r * a.sin(), 1.040 + r * a.cos(), 0.0), size, Quat::from_rotation_z(-a)));
        }
    }
    (s, Around::shape(wheel))
}

/// Talking: a hand that goes with its words, its head too.
fn talking(t: f32) -> (Stance, Around) {
    let long = 6.0;
    let mut s = Stance::easy();
    s.hips = Vec3::new(0.005 * sway(t, long, 1.0, 0.0), -0.003 + 0.003 * sway(t, long, 3.0, 0.0), 0.0);
    s.chest = bent(1.0, 4.0 * sway(t, long, 1.0, 0.1), 0.0);
    s.head = bent(1.0 + 2.5 * sway(t, long, 4.0, 0.0), 5.0 * sway(t, long, 1.0, 0.2), -3.0 + 2.5 * sway(t, long, 2.0, 0.0));
    s.hands[0] = Vec3::new(0.268 + 0.020 * sway(t, long, 3.0, 0.0), 0.325 + 0.034 * sway(t, long, 5.0, 0.0), 0.150 + 0.018 * sway(t, long, 2.0, 0.0));
    // The other joins in now and then.
    let both = there_and_back(t, 2.4, 2.8, 4.2, 4.8);
    s.hands[1] = mirror(AT_EASE).lerp(Vec3::new(-0.262, 0.300 + 0.030 * sway(t, long, 5.0, 0.3), 0.150), both);
    (s, Around::open(1.0, 1.7))
}

/// An answer heard out: a hop, arms up, the loose cubes thrown in the air.
fn happy(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let (up, crouch) = hop(t, 0.06, 0.46, 0.070);
    lift(&mut s, up, crouch);
    let joy = there_and_back(t, 0.0, 0.18, 0.95, 1.5);
    s.head = bent(-3.0 * joy, 0.0, 5.0 * sway(t, 2.4, 3.0, 0.0) * joy);
    for (i, k) in [1.0f32, -1.0].into_iter().enumerate() {
        let high = Vec3::new((0.338 + 0.014 * sway(t, 2.4, 9.0, 0.0)) * k, 0.545, 0.030);
        s.hands[i] = s.hands[i].lerp(high, joy);
    }
    (s, Around::open(1.0 + 0.40 * there_and_back(t, 0.05, 0.30, 0.42, 0.95), 1.5))
}

/// Looking for something: a magnifier in its hand, moved along, its head after it.
fn search(t: f32) -> (Stance, Around) {
    let long = 4.0;
    let along = sway(t, long, 1.0, 0.0);
    let mut s = Stance::easy();
    s.hips = Vec3::new(0.006 * along, -0.004, 0.0);
    s.spine = bent(2.0, 0.0, 1.0 * along);
    s.chest = bent(0.0, 5.0 + 6.0 * along, 0.0);
    s.head = bent(2.0 + 1.5 * sway(t, long, 2.0, 0.1), 9.0 + 7.0 * sway(t, long, 1.0, -0.05), 4.0);
    s.hands[0] = Vec3::new(0.330 + 0.012 * along, 0.470 + 0.012 * sway(t, long, 2.0, 0.0), 0.120);
    let b = s.bones();
    let (hand, _) = hand(&b, 0);
    let g = hand + Vec3::new(0.0, 0.0, 0.055);
    let tilt = 0.50 + 0.05 * sway(t, long, 2.0, 0.25);
    let axis = Vec3::new(tilt, 1.0, 0.05).normalize();
    let mut glass = pole(g - axis * 0.055, g + axis * 0.145, 5, 0.042);
    let turned = Quat::from_rotation_y(0.14) * Quat::from_rotation_z(-tilt.atan());
    for i in 0..15 {
        let a = TAU * i as f32 / 15.0;
        let p = g + axis * 0.265 + turned * (Vec3::new(a.sin(), a.cos(), 0.0) * 0.108);
        glass.push(floating(p, 0.044, turned * Quat::from_rotation_z(-a)));
    }
    (s, Around::shape(glass))
}

/// Music: it dances, notes bouncing with it.
fn music(t: f32) -> (Stance, Around) {
    let s = groove(t);
    let beat = (t * 2.0).fract();
    let bounce = 0.022 * (PI * beat).sin();
    let rock = 0.10 * sway(t, 8.0, 4.0, 0.0);
    let note = |rows: &[&str], p: Vec3, cell: f32, turn: Quat| -> Vec<(Cube, f32)> {
        let (h, w) = (rows.len() as f32, rows.iter().map(|r| r.len()).max().unwrap_or(0) as f32);
        rows.iter()
            .enumerate()
            .flat_map(|(j, r)| r.bytes().enumerate().filter(|(_, c)| *c == b'#').map(move |(i, _)| (i as f32, j as f32)))
            .map(|(i, j)| {
                let from = Vec3::new((i - (w - 1.0) / 2.0) * cell, ((h - 1.0) / 2.0 - j) * cell, 0.0);
                floating(p + turn * from, cell * 1.03, turn)
            })
            .collect()
    };
    let mut notes = note(&[" ######", " ######", " #    #", " #    #", "##   ##", "##   ##"], Vec3::new(0.330, 1.005 + bounce, 0.0), 0.037, Quat::from_rotation_y(-0.14) * Quat::from_rotation_z(-0.12 + rock));
    notes.extend(note(&[" ##", " # ", " # ", "## ", "## "], Vec3::new(-0.345, 0.955 + 0.022 - bounce, -0.02), 0.034, Quat::from_rotation_y(0.14) * Quat::from_rotation_z(0.16 - rock)));
    (s, Around::shape(notes))
}

/// How much of its fall a raindrop does between one key of the weather and the next.
const WEATHER_STEP: f32 = 3.0 / (4.0 * WEATHER_RATE);
const WEATHER_RATE: f32 = 15.0;

/// The weather: under an umbrella, rain falling round it.
fn weather(t: f32) -> (Stance, Around) {
    let long = 4.0;
    let rock = sway(t, long, 1.0, 0.0);
    let mut s = Stance::easy();
    s.hips = Vec3::new(0.007 * rock, -0.003, 0.0);
    s.spine = bent(0.0, 0.0, 1.0 * rock);
    s.head = bent(-2.0 + 1.0 * sway(t, long, 2.0, 0.0), 3.0 * sway(t, long, 1.0, 0.2), 2.0 + 1.5 * rock);
    s.hands[0] = Vec3::new(0.352, 0.448 + 0.006 * sway(t, long, 2.0, 0.0), 0.100);
    let b = s.bones();
    let (hand, _) = hand(&b, 0);
    let grip = hand + Vec3::new(0.012, 0.0, 0.050);
    // Its pole beside the head, to be seen; its roof leans over the head.
    let tip = Vec3::new(0.262 + 0.016 * rock, 1.105 + 0.006 * sway(t, long, 2.0, 0.0), 0.045);
    let along = (tip - grip).normalize();
    let axis = (along + Vec3::new(-0.20, 0.0, 0.02)).normalize();
    let turned = Quat::from_rotation_arc(Vec3::Y, axis);
    let mut all = pole(grip - along * 0.075, tip - along * 0.030, 13, 0.040);
    all.extend(roof().into_iter().map(|c| floating(tip - axis * 0.150 + turned * c.at, c.size, turned * c.turn)));
    let mut dice = Dice::new(6);
    for i in 0..12 {
        let side = if i % 2 == 0 { -1.0 } else { 1.0 };
        let x = if side < 0.0 { dice.between(-0.47, -0.29) } else { dice.between(0.53, 0.66) };
        let z = dice.between(-0.10, 0.10);
        // Three falls in the animation, each drop from where it is in its own.
        let k = (3.0 * t / long + i as f32 / 12.0 + 0.04 * dice.roll()).fract();
        // Gone for a whole step of the animation before it starts over and after: between the two
        // it goes up as a line goes from the one to the other, and was seen to.
        let size = 0.027 * there_and_back(k, WEATHER_STEP, WEATHER_STEP + 0.08, 0.90, 1.0 - WEATHER_STEP).max(HIDDEN);
        all.push(floating(Vec3::new(x, 1.300 - 1.000 * k, z), size, Quat::from_rotation_y(0.5) * Quat::from_rotation_x(0.4)));
    }
    (s, Around::shape(all))
}

// ---- What it is asked to do ----

/// A wave, when it is called and when it is asked: its left hand, beside its open corner.
fn wave(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let on = 1.0 - soft(t, 1.6, 2.0);
    let swing = sway(t, 2.0, 4.0, 0.0);
    s.hips = Vec3::new(-0.004 * on, -0.002, 0.0);
    s.spine = bent(0.0, 0.0, -2.0 * on);
    s.head = bent(0.0, 3.0 * on, (-5.0 + 1.5 * swing) * on);
    s.hands[0] = AT_EASE.lerp(Vec3::new(0.330 + 0.048 * swing, 0.535 - 0.012 * swing * swing, 0.070), on);
    (s, Around::open(1.0 + 0.15 * on, 1.5))
}

/// A dance of sixteen beats, two a second: from side to side, an arm up on either side in turn,
/// both rolling, and a turn at the end.
fn dance(t: f32) -> (Stance, Around) {
    (groove(t), Around::open(1.0 + 0.10 * (TAU * t * 2.0).sin(), 2.0))
}

fn groove(t: f32) -> Stance {
    let long = 8.0;
    let mut s = Stance::easy();
    // Down on every beat; over to a side and back every two.
    let down = 0.5 + 0.5 * (TAU * t * 2.0).cos();
    let side = sway(t, long, 8.0, 0.0);
    s.hips = Vec3::new(0.020 * side, -0.016 * down, 0.0);
    // The last two seconds, but for a beat at each end: once round.
    let round = soft(t, 6.25, 7.55);
    let still = 1.0 - there_and_back(t, 6.0, 6.3, 7.5, 7.9);
    s.turn = bent(0.0, 9.0 * side * still + 360.0 * round, 0.0);
    s.spine = bent(2.0, 0.0, -5.0 * side * still);
    s.chest = bent(0.0, -7.0 * side * still, 3.0 * side * still);
    s.head = bent(2.0 * down, -3.0 * side, 8.0 * side * still);
    // An arm up on the side it goes to, the other out and down: in turn, a beat each.
    let high = |k: f32| Vec3::new(0.336 * k, 0.550, 0.050);
    let low = |k: f32| Vec3::new(0.366 * k, 0.262, 0.075);
    let k = (0.5 + 0.75 * side).clamp(0.0, 1.0);
    let step = [low(1.0).lerp(high(1.0), k), high(-1.0).lerp(low(-1.0), k)];
    // The third bar: both before it, rolling round each other.
    let (sin, cos) = (TAU * t * 2.0).sin_cos();
    let roll = [Vec3::new(0.060, 0.330 + 0.050 * sin, 0.205 + 0.034 * cos), Vec3::new(-0.060, 0.330 - 0.050 * sin, 0.205 - 0.034 * cos)];
    let rolling = there_and_back(t, 3.8, 4.1, 5.8, 6.2);
    let turning = there_and_back(t, 6.0, 6.3, 7.5, 7.9);
    for i in 0..2 {
        let k = if i == 0 { 1.0 } else { -1.0 };
        s.hands[i] = step[i].lerp(roll[i], rolling).lerp(Vec3::new(0.352 * k, 0.420, 0.030), turning);
    }
    // The foot it comes off is lifted, and both go round with it.
    let facing = s.turn;
    for (i, k) in [1.0f32, -1.0].into_iter().enumerate() {
        let lifted = (-side * k).max(0.0) * still + 0.5 * turning * (0.5 + 0.5 * (TAU * t * 2.0 + if i == 0 { 0.0 } else { PI }).sin());
        let stand = at(LEGS[i] + 2) * Vec3::new(1.0, 0.0, 1.0);
        let turned = Quat::from_rotation_y((360.0 * round).to_radians());
        s.feet[i] = turned * stand - stand + Vec3::Y * 0.028 * lifted + turned * Vec3::new(0.016 * k * lifted, 0.0, 0.010 * lifted);
        s.steps[i] = turned * Quat::from_rotation_x(0.25 * lifted);
    }
    s.turn = facing;
    s
}

/// A jump on the spot.
fn jump(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let (up, crouch) = hop(t, 0.26, 0.72, 0.115);
    lift(&mut s, up, crouch + 0.030 * there_and_back(t, 0.0, 0.18, 0.24, 0.32));
    let fly = there_and_back(t, 0.20, 0.40, 0.62, 0.86);
    s.head = bent(4.0 * there_and_back(t, 0.0, 0.18, 0.24, 0.40) - 5.0 * fly, 0.0, 0.0);
    for (i, k) in [1.0f32, -1.0].into_iter().enumerate() {
        let back = there_and_back(t, 0.0, 0.18, 0.22, 0.34);
        s.hands[i] += Vec3::new(0.02 * k, 0.03, -0.09) * back;
        s.hands[i] = s.hands[i].lerp(Vec3::new(0.340 * k, 0.520, 0.040), fly);
    }
    (s, Around::open(1.0 - 0.15 * fly + 0.5 * there_and_back(t, 0.55, 0.75, 0.80, 1.25), 1.6))
}

/// Three cheers: both arms up, a hop with each.
fn cheer(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let k = t / 0.6;
    let (up, crouch) = hop(k.fract() * 0.6, 0.08, 0.42, 0.050);
    let on = 1.0 - soft(t, 1.55, 1.8);
    lift(&mut s, up * on, crouch * on);
    s.head = bent(-4.0 * on, 0.0, 4.0 * sway(t, 1.8, 1.5, 0.0) * on);
    for (i, k) in [1.0f32, -1.0].into_iter().enumerate() {
        s.hands[i] = s.hands[i].lerp(Vec3::new(0.330 * k, 0.505 + 0.9 * up, 0.045), on);
    }
    (s, Around::open(1.0 + 7.0 * up, 1.6))
}

/// Its hands together, six times.
fn clap(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let on = 1.0 - soft(t, 1.5, 1.8);
    let apart = 0.5 - 0.5 * (TAU * t * 4.0).cos();
    s.hips.y = -0.006 * (1.0 - apart) * on;
    s.head = bent(0.0, 0.0, 4.0 * sway(t, 1.8, 2.0, 0.0) * on);
    for (i, k) in [1.0f32, -1.0].into_iter().enumerate() {
        s.hands[i] = s.hands[i].lerp(Vec3::new((0.043 + 0.075 * apart) * k, 0.372, 0.232 - 0.030 * apart), on);
        s.elbows[i] = Vec3::new(k, -0.5, 0.0);
    }
    (s, Around::open(1.0, 1.6))
}

/// Once round, on its toes.
fn spin(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let round = Quat::from_rotation_y(TAU * soft(t, 0.05, 1.10));
    let out = there_and_back(t, 0.0, 0.25, 0.85, 1.25);
    s.turn = round;
    s.hips.y = 0.012 * out;
    for (i, k) in [1.0f32, -1.0].into_iter().enumerate() {
        s.hands[i] = s.hands[i].lerp(Vec3::new(0.392 * k, 0.400, 0.0), out);
        let stand = at(LEGS[i] + 2) * Vec3::new(1.0, 0.0, 1.0);
        s.feet[i] = round * stand - stand + Vec3::Y * (0.012 + 0.012 * sway(t, 1.3, 4.0, 0.5 * i as f32)) * out;
        s.steps[i] = round;
    }
    (s, Around::open(1.0 + 0.35 * out, 1.4))
}

/// Yes, twice.
fn nod(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let on = there_and_back(t, 0.0, 0.10, 1.0, 1.3);
    s.head = bent(13.0 * (0.5 - 0.5 * (TAU * t / 0.55).cos()) * on, 0.0, -2.0);
    s.chest = bent(1.5 * on, 0.0, 0.0);
    (s, Around::open(1.0, 1.3))
}

/// No, twice.
fn shake(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let on = there_and_back(t, 0.0, 0.12, 1.15, 1.5);
    s.head = bent(2.0 * on, 19.0 * (TAU * t / 0.62).sin() * on, 0.0);
    (s, Around::open(1.0, 1.5))
}

/// A bow, a hand before it.
fn bow(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let down = there_and_back(t, 0.05, 0.70, 1.35, 2.1);
    s.hips = Vec3::new(0.0, -0.004, -0.030) * down;
    s.spine = bent(17.0 * down, 0.0, 0.0);
    s.chest = bent(14.0 * down, 0.0, 0.0);
    s.head = bent(14.0 * down, 0.0, 0.0);
    s.hands[0] = AT_EASE.lerp(Vec3::new(0.030, 0.300, 0.190), there_and_back(t, 0.0, 0.5, 1.6, 2.2));
    s.hands[1] = mirror(AT_EASE).lerp(Vec3::new(-0.330, 0.250, -0.020), down);
    (s, Around::open(1.0 - 0.25 * down, 1.0))
}

/// Who knows: its hands out, its shoulders up.
fn shrug(t: f32) -> (Stance, Around) {
    let mut s = Stance::easy();
    let up = there_and_back(t, 0.05, 0.35, 1.10, 1.5);
    s.shrug = 0.32 * up;
    s.head = bent(-1.0, 0.0, 9.0 * up);
    for (i, k) in [1.0f32, -1.0].into_iter().enumerate() {
        s.hands[i] = s.hands[i].lerp(Vec3::new(0.350 * k, 0.345, 0.110), up);
        s.elbows[i] = Vec3::new(k, -1.0, -0.2);
    }
    (s, Around::open(1.0 + 0.2 * up, 1.0))
}

/// Off the floor between `from` and `to`, `high` at the most: how high, and how far it crouches
/// as it comes down.
fn hop(t: f32, from: f32, to: f32, high: f32) -> (f32, f32) {
    let k = ((t - from) / (to - from)).clamp(0.0, 1.0);
    (high * 4.0 * k * (1.0 - k), 0.024 * there_and_back(t, to - 0.03, to + 0.05, to + 0.06, to + 0.26))
}

/// The whole of it `up` off the floor, and its hips down by `crouch`.
fn lift(s: &mut Stance, up: f32, crouch: f32) {
    s.hips.y += up - crouch;
    for (i, foot) in s.feet.iter_mut().enumerate() {
        foot.y += up;
        // Its feet hang a little as it flies.
        s.steps[i] = Quat::from_rotation_x((3.5 * up).min(0.3));
    }
}

// ---- What its cubes make ----

/// A cube of a shape, coloured as the mark is where it floats.
fn floating(at: Vec3, size: f32, turn: Quat) -> (Cube, f32) {
    (Cube::turned(at, size, turn), across(at.x))
}

/// Where a hand is, and how it is turned.
fn hand(b: &[(Vec3, Quat)], side: usize) -> (Vec3, Quat) {
    let (p, q) = b[ARMS[side] + 2];
    let out = if side == 0 { Vec3::X } else { Vec3::NEG_X };
    (p + q * out * HAND, q)
}

/// `n` cubes in a row.
fn pole(a: Vec3, b: Vec3, n: usize, size: f32) -> Vec<(Cube, f32)> {
    let turn = Quat::from_rotation_arc(Vec3::Y, (b - a).normalize_or(Vec3::Y));
    (0..n).map(|i| floating(a.lerp(b, (i as f32 + 0.5) / n as f32), size, turn)).collect()
}

/// The ear it listens with, on the open side of its head: rings of cubes that open as a flower
/// does. `open` of its length and width; each ring wider by what `breath` says of it.
fn ear(b: &[(Vec3, Quat)], open: f32, breath: impl Fn(usize) -> f32) -> Vec<(Cube, f32)> {
    let root = HEAD.round(66.0, 0.060, -0.006);
    let axis = Vec3::new(0.78, 0.46, 0.50).normalize();
    let across = Vec3::Y.cross(axis).normalize();
    let frame = Quat::from_mat3(&Mat3::from_cols(across, axis, across.cross(axis)));
    let (head, turned) = b[HEAD_BONE];
    let mut all = Vec::new();
    for (ring, (off, wide, n, size)) in [(0.018, 0.028, 5usize, 0.036), (0.053, 0.042, 7, 0.038), (0.090, 0.062, 9, 0.043), (0.130, 0.091, 12, 0.048), (0.174, 0.130, 15, 0.055)].into_iter().enumerate() {
        // Half open, it is as long, and its last rings close to a bud.
        let wide = wide * (open + (1.0 - open) * (1.0 - 0.12 * ring as f32)) * (1.0 + breath(ring));
        let size = size * (0.55 + 0.45 * open);
        for i in 0..n {
            let a = TAU * (i as f32 + 0.5 * (n % 2) as f32) / n as f32;
            let p = root + frame * Vec3::new(wide * a.sin(), off * (0.72 + 0.28 * open), wide * a.cos());
            let q = frame * Quat::from_rotation_y(a);
            all.push(floating(head + turned * (p - at(HEAD_BONE)), size, (turned * q).normalize()));
        }
    }
    all
}

/// The roof of an umbrella, about its middle: the upper half of a wide round shape.
fn roof() -> Vec<Cube> {
    let all = Round { middle: Vec3::ZERO, half: Vec3::new(0.345, 0.170, 0.345), square: 2.0, upright: 2.0 };
    all.cubes(0.088, 0.04, 0.02, 0.0).into_iter().filter(|c| c.at.y > 0.010).collect()
}

/// Where between the mark's colours each of the cubes that make its shapes is. They are shared by
/// every shape, so there are of each colour as many as the shape that needs the most of it does.
pub fn parts() -> Vec<f32> {
    // Every shape's cubes by the tenth of the colours they are in; the most in each.
    const TENTHS: usize = 10;
    let mut most = [0usize; TENTHS];
    for act in ACTS {
        let (_, around) = (act.at)(0.0);
        let mut here = [0usize; TENTHS];
        for (_, t) in &around.shape {
            here[((t * TENTHS as f32) as usize).min(TENTHS - 1)] += 1;
        }
        for (m, h) in most.iter_mut().zip(here) {
            *m = (*m).max(h);
        }
    }
    most.into_iter().enumerate().flat_map(|(k, n)| (0..n).map(move |i| (k as f32 + (i as f32 + 0.5) / n as f32) / TENTHS as f32)).collect()
}

/// Which of the parts each cube of a shape is: the nearest in colour not yet taken.
fn taken(shape: &[(Cube, f32)], parts: &[f32]) -> Vec<usize> {
    let mut free = vec![true; parts.len()];
    shape
        .iter()
        .map(|(_, t)| {
            let k = (0..parts.len()).filter(|k| free[*k]).min_by(|a, b| (parts[*a] - t).abs().total_cmp(&(parts[*b] - t).abs())).expect("as many parts as any shape has cubes");
            free[k] = false;
            k
        })
        .collect()
}

// ---- As animations of the figure ----

/// Where one of its corner's cubes is as it stirs, `t` seconds into an animation `long` seconds
/// long that starts over without a jump.
fn stirring(open: &Cube, home: &Cube, k: usize, t: f32, long: f32, stir: f32) -> Cube {
    let mut dice = Dice::new(100 + k as u64);
    let far = open.at.distance(home.at);
    let times = (long / 5.0).round().max(1.0);
    let turn = |dice: &mut Dice, more: f32| sway(t, long, times * more, dice.roll());
    // Those furthest from the head stir the most.
    let much = (0.0025 + 0.055 * far).min(0.016) * stir;
    let twice = if dice.roll() < 0.4 { 2.0 } else { 1.0 };
    let aside = Vec3::new(turn(&mut dice, 1.0), turn(&mut dice, twice), turn(&mut dice, 1.0)) * much;
    let tumble = Vec3::new(turn(&mut dice, 1.0), turn(&mut dice, 1.0), turn(&mut dice, 1.0)) * (1.6 * far).min(0.45) * stir.min(1.4);
    Cube { at: open.at + aside, size: open.size, turn: (Quat::from_scaled_axis(tumble) * open.turn).normalize() }
}

/// The animations, as a glTF file has them: a track for each bone and each loose cube that is not
/// where it is at rest. `first` is the first loose cube's node.
pub fn animations(being: &Being, data: &mut Data, first: usize) -> Vec<Value> {
    let parts = parts();
    let corner = being.loose.len() - parts.len();
    let once = data.floats("SCALAR", 1, &[0.0]);
    data.accessors[once]["min"] = json!([0.0]);
    data.accessors[once]["max"] = json!([0.0]);
    ACTS.iter()
        .map(|act| {
            let count = (act.long * act.rate).round() as usize;
            let times: Vec<f32> = (0..=count).map(|i| act.long * i as f32 / count as f32).collect();
            let mut bones: Vec<Vec<Quat>> = vec![Vec::new(); BONES.len()];
            let mut hips: Vec<Vec3> = Vec::new();
            let mut cubes: Vec<Vec<Cube>> = vec![Vec::new(); being.loose.len()];
            let like = ACTS.iter().find(|a| act.name == HEARD.0 && a.name == HEARD.1).unwrap_or(act);
            let which = taken(&(like.at)(0.0).1.shape, &parts);
            for t in &times {
                let (stance, around) = (act.at)(*t);
                let b = stance.bones();
                for k in 0..BONES.len() {
                    let on = BONES[k].1.map_or(Quat::IDENTITY, |p| b[p].1);
                    bones[k].push((on.inverse() * b[k].1).normalize());
                }
                hips.push(b[HIPS].0);
                for (k, l) in being.loose.iter().enumerate() {
                    let home = if around.open < 1.0 { 1.0 - around.open } else { 0.0 };
                    let mut c = if k < corner { stirring(&l.open, &l.home, k, *t, act.long, around.stir) } else { l.open };
                    if around.open > 1.0 {
                        // Thrown further than at rest, the way it went.
                        c.at += (l.open.at - l.home.at) * (around.open - 1.0);
                    }
                    if home > 0.0 {
                        c = Cube { at: c.at.lerp(l.home.at, home), size: c.size + (l.home.size - c.size) * home, turn: c.turn.slerp(l.home.turn, home) };
                    }
                    cubes[k].push(c);
                }
                let (head, turned) = b[HEAD_BONE];
                for ((c, _), k) in around.shape.iter().zip(&which) {
                    let own = Cube { at: turned.inverse() * (c.at - head), size: c.size, turn: (turned.inverse() * c.turn).normalize() };
                    *cubes[corner + k].last_mut().expect("a cube at this time") = own;
                }
            }
            let input = data.floats("SCALAR", 1, &times);
            data.accessors[input]["min"] = json!([0.0]);
            data.accessors[input]["max"] = json!([act.long]);
            let mut out = Tracks { data, input, once, samplers: Vec::new(), channels: Vec::new() };
            for (k, turns) in bones.iter().enumerate() {
                out.turns(k, turns, Quat::IDENTITY);
            }
            out.places("translation", HIPS, &hips, at(HIPS));
            for (k, l) in being.loose.iter().enumerate() {
                let all = &cubes[k];
                out.places("translation", first + k, &all.iter().map(|c| c.at).collect::<Vec<_>>(), l.open.at);
                out.turns(first + k, &all.iter().map(|c| c.turn).collect::<Vec<_>>(), l.open.turn);
                out.places("scale", first + k, &all.iter().map(|c| Vec3::splat(c.size)).collect::<Vec<_>>(), Vec3::splat(l.open.size));
            }
            let mut animation = json!({"name": act.name, "samplers": out.samplers, "channels": out.channels});
            if let Some(face) = act.face {
                animation["extras"]["face"] = json!(face);
            }
            if act.name == HEARD.0 {
                animation["extras"]["quiet"] = json!(HEARD.1);
            }
            animation
        })
        .collect()
}

/// An animation's tracks as they are gathered.
struct Tracks<'a> {
    data: &'a mut Data,
    /// Its times, and the one time of a track that says the same all through.
    input: usize,
    once: usize,
    samplers: Vec<Value>,
    channels: Vec<Value>,
}

impl Tracks<'_> {
    fn add(&mut self, path: &str, node: usize, kind: &str, width: usize, values: &[f32]) {
        let same = values.chunks_exact(width).all(|v| v.iter().zip(values).all(|(a, b)| (a - b).abs() < 1e-5));
        let (input, values) = if same { (self.once, &values[..width]) } else { (self.input, values) };
        let output = self.data.floats(kind, width, values);
        self.channels.push(json!({"sampler": self.samplers.len(), "target": {"node": node, "path": path}}));
        self.samplers.push(json!({"input": input, "output": output}));
    }

    /// Places or sizes: nothing for a node that stays as it is at rest.
    fn places(&mut self, path: &str, node: usize, values: &[Vec3], rest: Vec3) {
        if values.iter().all(|v| v.distance(rest) < 1e-5) {
            return;
        }
        self.add(path, node, "VEC3", 3, &values.iter().flat_map(|v| v.to_array()).collect::<Vec<f32>>());
    }

    fn turns(&mut self, node: usize, values: &[Quat], rest: Quat) {
        if values.iter().all(|q| q.dot(rest).abs() > 1.0 - 1e-7) {
            return;
        }
        // Each the near way round from the one before it.
        let mut last = rest;
        let all: Vec<f32> = values
            .iter()
            .flat_map(|q| {
                last = if q.dot(last) < 0.0 { -*q } else { *q };
                last.to_array()
            })
            .collect();
        self.add("rotation", node, "VEC4", 4, &all);
    }
}
