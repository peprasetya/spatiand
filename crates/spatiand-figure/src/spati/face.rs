//! Spati's face: two tall eyes with a light in each, and a small smile -- the SpatiPal icon's --
//! and the glasses of Spatiand's own mark.
//!
//! An eye and the mouth are one patch each, a rounded tile lying on the head. A face it can make
//! is the same patch with other measures ([`looks`]), so that each is a morph target of it, and
//! the room blinks it, moves its mouth and holds a face as it does any figure's, by the names
//! VRM gives them.

use glam::Vec3;

use super::shape::{on, Hang, Mesh, Round};

/// Dark, a little blue: its eyes and its mouth.
const INK: Vec3 = Vec3::new(0.010, 0.013, 0.050);
const WHITE: Vec3 = Vec3::new(1.0, 1.0, 1.0);
/// The glasses' own, a cool white.
const FRAME: Vec3 = Vec3::new(0.95, 0.965, 1.0);

/// A patch on the front of the head: where its middle is (from the head's), how wide, how far it
/// goes up and down from its middle line, how that line bows (up in the middle, `+`), and how it
/// leans (its outer end down, `+`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Patch {
    at: (f32, f32),
    wide: f32,
    up: f32,
    down: f32,
    bow: f32,
    lean: f32,
}

/// An eye, open; the other is its mirror image.
const EYE: Patch = Patch { at: (0.108, -0.002), wide: 0.056, up: 0.051, down: 0.051, bow: 0.0, lean: 0.0 };
/// Its mouth, a small smile.
const MOUTH: Patch = Patch { at: (0.0, -0.112), wide: 0.092, up: 0.0068, down: 0.0068, bow: -0.020, lean: 0.0 };

/// A face it can make: its eyes, its mouth, and how much of the light in its eyes is left.
struct Look {
    name: &'static str,
    eyes: [Patch; 2],
    mouth: Patch,
    light: f32,
}

fn looks() -> Vec<Look> {
    let eye = |f: &dyn Fn(&mut Patch)| {
        let mut e = EYE;
        f(&mut e);
        e
    };
    let mouth = |wide: f32, up: f32, down: f32, bow: f32| Patch { wide, up, down, bow, ..MOUTH };
    let look = |name, eyes: Patch, mouth: Patch, light: f32| Look { name, eyes: [eyes; 2], mouth, light };
    let line = Patch { at: (EYE.at.0, EYE.at.1 - 0.012), wide: 0.068, up: 0.0075, down: 0.0075, bow: -0.008, lean: 0.0 };
    // Eyes that smile: two arches.
    let arch = Patch { at: (EYE.at.0, EYE.at.1 - 0.014), wide: 0.082, up: 0.0095, down: 0.0095, bow: 0.036, lean: 0.0 };
    let aside = |x: f32, y: f32| {
        let mut l = look("", EYE, MOUTH, 1.0);
        // The first eye is its own left one: `x` is towards its left for both.
        for (e, s) in l.eyes.iter_mut().zip([1.0, -1.0]) {
            e.at = (EYE.at.0 + x * s, EYE.at.1 + y);
        }
        l
    };
    vec![
        look("blink", line, MOUTH, 0.0),
        Look { name: "blinkLeft", eyes: [line, EYE], mouth: MOUTH, light: 1.0 },
        Look { name: "blinkRight", eyes: [EYE, line], mouth: MOUTH, light: 1.0 },
        look("happy", arch, mouth(0.104, 0.0075, 0.016, -0.026), 0.0),
        look("relaxed", eye(&|e| (e.wide, e.up, e.down) = (0.068, 0.010, 0.030)), mouth(0.080, 0.0066, 0.0066, -0.016), 0.8),
        look("surprised", eye(&|e| (e.wide, e.up, e.down) = (0.066, 0.062, 0.060)), mouth(0.058, 0.015, 0.018, 0.0), 1.2),
        look("sad", eye(&|e| (e.up, e.down, e.lean) = (0.034, 0.044, 0.024)), mouth(0.072, 0.0066, 0.0066, 0.018), 0.9),
        look("angry", eye(&|e| (e.up, e.down, e.lean) = (0.030, 0.040, -0.026)), mouth(0.070, 0.0066, 0.0066, 0.008), 0.9),
        // Its words' shapes come on top of the face it keeps, whose mouth may be small already: they
        // draw it in by little, or a surprised one was a slit at every "oh".
        look("aa", EYE, mouth(0.084, 0.010, 0.036, -0.010), 1.0),
        look("ih", EYE, mouth(0.078, 0.008, 0.024, -0.014), 1.0),
        look("ou", EYE, mouth(0.052, 0.013, 0.022, -0.004), 1.0),
        look("ee", EYE, mouth(0.094, 0.008, 0.020, -0.018), 1.0),
        look("oh", EYE, mouth(0.062, 0.014, 0.028, -0.006), 1.0),
        Look { name: "lookUp", ..aside(0.0, 0.026) },
        Look { name: "lookDown", ..aside(0.0, -0.024) },
        Look { name: "lookLeft", ..aside(0.022, 0.0) },
        Look { name: "lookRight", ..aside(-0.022, 0.0) },
    ]
}

/// The faces it can make, by VRM's names.
pub fn names() -> Vec<&'static str> {
    looks().iter().map(|l| l.name).collect()
}

/// The faces that shut its eyes: with one of them it does not blink as well.
pub const SHUT: &[&str] = &["happy"];

/// How many points round a patch's outline, and how many steps in from it to its middle.
const ROUND: usize = 40;
const STEPS: usize = 4;

/// A patch's points on the head: rings from its outline in to its middle, bulging as a drop does.
/// `out` is how far in front of the cubes its edge is, `deep` how much further its middle.
fn points(head: &Round, p: &Patch, mirror: f32, out: f32, deep: f32) -> Vec<Vec3> {
    // The outline of the patch at rest is a pill; a wide one's is as round, so that a point keeps
    // its place on it whatever shape it takes.
    let mut all = Vec::with_capacity(ROUND * STEPS + 1);
    for step in 0..=STEPS {
        let k = 1.0 - step as f32 / STEPS as f32;
        for i in 0..if step == STEPS { 1 } else { ROUND } {
            let (s, c) = (std::f32::consts::TAU * i as f32 / ROUND as f32).sin_cos();
            // A point of the outline, between a round one and a square one: `a` across, `b` up.
            let soft = |v: f32| v.signum() * v.abs().powf(0.72);
            let (a, b) = (soft(c) * k, soft(s) * k);
            let line = p.bow * (1.0 - a * a) - p.lean * a;
            let x = p.at.0 + a * p.wide * 0.5;
            let y = p.at.1 + line + b * if b > 0.0 { p.up } else { p.down };
            let bulge = (1.0 - k * k).sqrt();
            all.push(head.front(x * mirror, y, out + deep * bulge));
        }
    }
    all
}

/// The triangles of a patch's points.
fn sheet(m: &mut Mesh, at: &[Vec3], color: Vec3, hang: Hang) {
    let first = m.positions.len() as u32;
    let middle = at[at.len() - 1];
    for (i, p) in at.iter().enumerate() {
        // Facing out of the head, and out from its middle at its edge.
        let edge = 1.0 - (i / ROUND) as f32 / STEPS as f32;
        let out = (*p - middle) * Vec3::new(1.0, 1.0, 0.0);
        m.positions.push(*p);
        m.normals.push((Vec3::Z + out.normalize_or_zero() * edge * edge * 1.6).normalize());
        m.colors.push([color.x.powf(1.0 / 2.2), color.y.powf(1.0 / 2.2), color.z.powf(1.0 / 2.2), 1.0]);
        m.hangs.push(hang);
    }
    let r = ROUND as u32;
    for s in 0..STEPS as u32 {
        for i in 0..r {
            let (a, b) = (first + s * r + i, first + s * r + (i + 1) % r);
            if s + 1 == STEPS as u32 {
                m.indices.extend_from_slice(&if faces_out(m, a, b, first + s * r + r) { [a, b, first + s * r + r] } else { [a, first + s * r + r, b] });
            } else {
                let (c, d) = (b + r, a + r);
                let flip = !faces_out(m, a, b, c);
                m.indices.extend_from_slice(&if flip { [a, c, b, a, d, c] } else { [a, b, c, a, c, d] });
            }
        }
    }
}

fn faces_out(m: &Mesh, a: u32, b: u32, c: u32) -> bool {
    let p = |i: u32| m.positions[i as usize];
    (p(b) - p(a)).cross(p(c) - p(a)).z >= 0.0
}

/// One piece of its face: as it is, and how each of its looks moves it.
pub struct Piece {
    pub mesh: Mesh,
    pub moves: Vec<Vec<Vec3>>,
}

/// Its eyes and mouth, and the light in its eyes: two pieces, each with a move for every look.
pub fn face(head: &Round) -> [Piece; 2] {
    let looks = looks();
    let mut ink = Mesh::default();
    let mut light = Mesh::default();
    let all_ink = |eyes: &[Patch; 2], mouth: &Patch| -> Vec<Vec<Vec3>> {
        vec![points(head, &eyes[0], 1.0, 0.007, 0.011), points(head, &eyes[1], -1.0, 0.007, 0.011), points(head, mouth, 1.0, 0.005, 0.007)]
    };
    // The light in an eye: up and towards its own left in both, as one lamp makes it.
    let glints = |eyes: &[Patch; 2], left: f32| -> Vec<Vec<Vec3>> {
        eyes.iter()
            .zip([1.0f32, -1.0])
            .map(|(e, s)| {
                // An eye that is shut has none, whatever the other does.
                let k = if e.up + e.down < 0.03 { 0.0 } else { left };
                let glint = Patch { at: (e.at.0 * s - e.wide * 0.17, e.at.1 + (e.up + e.down) * 0.25), wide: e.wide * 0.32 * k, up: e.up * 0.26 * k, down: e.down * 0.26 * k, bow: 0.0, lean: 0.0 };
                points(head, &glint, 1.0, if k > 0.0 { 0.0165 } else { 0.0 }, 0.004)
            })
            .collect()
    };
    let rest = [EYE; 2];
    for p in all_ink(&rest, &MOUTH) {
        sheet(&mut ink, &p, INK, on(0));
    }
    for p in glints(&rest, 1.0) {
        sheet(&mut light, &p, WHITE, on(0));
    }
    let moved = |mesh: &Mesh, to: Vec<Vec<Vec3>>| to.into_iter().flatten().zip(&mesh.positions).map(|(a, b)| a - *b).collect::<Vec<Vec3>>();
    let ink_moves = looks.iter().map(|l| moved(&ink, all_ink(&l.eyes, &l.mouth))).collect();
    let light_moves = looks.iter().map(|l| moved(&light, glints(&l.eyes, l.light))).collect();
    [Piece { mesh: ink, moves: ink_moves }, Piece { mesh: light, moves: light_moves }]
}

/// Spatiand's own glasses, as its mark draws them, on the head: rounder below than above, a
/// bridge, and an arm along either side.
pub fn glasses(head: &Round) -> Mesh {
    const LENS: (f32, f32) = (0.111, 0.004);
    const HALF: (f32, f32) = (0.095, 0.080);
    const THICK: f32 = 0.0098;
    const OUT: f32 = 0.028;
    let mut m = Mesh::default();
    for s in [-1.0f32, 1.0] {
        let mut rim = Vec::new();
        for (sx, sy, from, r) in [(1.0, 1.0, 0.0, 0.030), (-1.0, 1.0, 90.0, 0.030), (-1.0, -1.0, 180.0, 0.060), (1.0, -1.0, 270.0, 0.060f32)] {
            for k in 0..=6 {
                let (sin, cos) = (from + 90.0 * k as f32 / 6.0f32).to_radians().sin_cos();
                let x = s * LENS.0 + sx * (HALF.0 - r) + r * cos;
                let y = LENS.1 + sy * (HALF.1 - r) + r * sin;
                let mut p = head.front(x, 0.0, OUT);
                p.y = head.middle.y + y;
                rim.push(p);
            }
        }
        m.wire(&rim, THICK, true, FRAME, on(0));
        // Its arm: from the rim's outer side back along the head, sinking between the cubes.
        let y = LENS.1 + HALF.1 * 0.6;
        let mut start = head.front(s * (LENS.0 + HALF.0), 0.0, OUT);
        start.y = head.middle.y + y;
        let from = (start.x.abs() - head.middle.x).atan2(start.z - head.middle.z).to_degrees();
        let mut arm = vec![start];
        for k in 0..8 {
            let a = from + 6.0 + (92.0 - from - 6.0) * k as f32 / 7.0;
            arm.push(head.round(s * a, y, 0.013 - 0.017 * ((a - from) / 24.0).min(1.0)));
        }
        m.wire(&arm, THICK * 0.75, false, FRAME, on(0));
    }
    let gap = LENS.0 - HALF.0;
    let bridge: Vec<Vec3> = (0..7)
        .map(|k| {
            let t = k as f32 / 3.0 - 1.0;
            let mut p = head.front(gap * t, 0.0, OUT);
            p.y = head.middle.y + LENS.1 + HALF.1 * 0.48 + 0.012 * (1.0 - t * t);
            p
        })
        .collect();
    m.wire(&bridge, THICK, false, FRAME, on(0));
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head() -> Round {
        super::super::HEAD
    }

    #[test]
    fn every_look_moves_its_face_and_no_look_leaves_the_head() {
        let [ink, light] = face(&head());
        assert_eq!(ink.moves.len(), names().len());
        assert_eq!(light.moves.len(), names().len());
        for (name, moves) in names().iter().zip(&ink.moves) {
            assert_eq!(moves.len(), ink.mesh.positions.len());
            let most = moves.iter().map(|m| m.length()).fold(0.0f32, f32::max);
            assert!(most > 0.004 && most < 0.09, "{name} moves it by {most}");
        }
        for p in &ink.mesh.positions {
            assert!(p.z > 0.15 && p.is_finite(), "{p}");
        }
    }

    #[test]
    fn a_shut_eye_is_a_line_with_no_light_in_it() {
        let [ink, light] = face(&head());
        let k = names().iter().position(|n| *n == "blink").unwrap();
        let tall = |of: &dyn Fn(usize) -> Vec3, n: std::ops::Range<usize>| {
            let y: Vec<f32> = n.map(|i| of(i).y).collect();
            y.iter().fold(f32::MIN, |a, b| a.max(*b)) - y.iter().fold(f32::MAX, |a, b| a.min(*b))
        };
        let eye = 0..ROUND * STEPS + 1;
        assert!((tall(&|i| ink.mesh.positions[i], eye.clone()) - 0.102).abs() < 0.004);
        assert!(tall(&|i| ink.mesh.positions[i] + ink.moves[k][i], eye.clone()) < 0.025);
        // The light shrinks to nothing, behind the eye.
        assert!(tall(&|i| light.mesh.positions[i] + light.moves[k][i], eye) < 0.001);
    }
}
