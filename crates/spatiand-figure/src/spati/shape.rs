//! What Spati is made of: cubes with round edges, laid in rows round soft shapes, and the smooth
//! pieces of its face -- as places, normals, colours and triangles.
//!
//! The figure's own frame, as a glTF file's: +X its own left, +Y up, +Z its front. Its body is
//! about 0.84 tall; the room makes it as tall as it draws a figure.

use glam::{Mat3, Quat, Vec3};

/// The mark's colours, in linear light: `#16e6c0`, `#37a6f7`, `#8f6bf2`.
const TEAL: Vec3 = Vec3::new(0.006, 0.660, 0.560);
const BLUE: Vec3 = Vec3::new(0.038, 0.381, 0.930);
const VIOLET: Vec3 = Vec3::new(0.275, 0.147, 0.888);
/// What the edges of a cube of light go towards.
const PALE: Vec3 = Vec3::new(0.80, 0.95, 1.0);

/// The mark's colour at `t`: 0 its teal, 1 its violet.
pub fn mark(t: f32) -> Vec3 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.45 { TEAL.lerp(BLUE, t / 0.45) } else { BLUE.lerp(VIOLET, (t - 0.45) / 0.55) }
}

/// Where between the mark's colours a cube at `x` is: they run across the whole figure.
pub fn across(x: f32) -> f32 {
    ((x + 0.27) / 0.56).clamp(0.0, 1.0)
}

/// A colour in linear light, `pale` of the way to the pale of an edge, as a screen takes it: the
/// room shows a figure's colours as they are. Its alpha is how much of it is the colour, for the
/// room to put another in its place (`colors`).
fn shown(c: Vec3, pale: f32) -> [f32; 4] {
    let f = |x: f32| if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.max(0.0).powf(1.0 / 2.4) - 0.055 };
    let c = c.lerp(PALE, pale);
    [f(c.x), f(c.y), f(c.z), 1.0 - pale]
}

/// Chance, the same at every start: Spati looks the same each time.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Dice {
        Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5D58_8B65_6C07_8965)
    }

    /// The dice for a place: the same for its mirror image, so that a face stays even.
    pub fn at(p: Vec3) -> Dice {
        // Coarsely: the way round to a place and to its mirror image are not to the hair as long.
        let r = |v: f32| (v * 40.0).round() as i64 as u64;
        Dice::new(r(p.x.abs()).wrapping_mul(7919) ^ r(p.y).wrapping_mul(104_729) ^ r(p.z).wrapping_mul(1_299_709))
    }

    /// 0 to 1.
    pub fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.roll()
    }

    /// About 0, mostly within 1 of it.
    pub fn about(&mut self) -> f32 {
        (-2.0 * self.roll().max(1e-6).ln()).sqrt() * (std::f32::consts::TAU * self.roll()).cos()
    }

    pub fn point(&mut self) -> Vec3 {
        Vec3::new(self.about(), self.about(), self.about())
    }

    /// Turned a little, by about `k` radians each way.
    pub fn turn(&mut self, k: f32) -> Quat {
        let v = self.point() * k;
        Quat::from_scaled_axis(v)
    }
}

/// One cube: its middle, how large, and how it is turned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cube {
    pub at: Vec3,
    pub size: f32,
    pub turn: Quat,
}

impl Cube {
    pub fn new(at: Vec3, size: f32) -> Cube {
        Cube { at, size, turn: Quat::IDENTITY }
    }

    pub fn turned(at: Vec3, size: f32, turn: Quat) -> Cube {
        Cube { at, size, turn }
    }
}

/// A soft wide shape: half as large each way as `half`; how square it is seen from above
/// (`square`) and from the side (`upright`): 2 round, more squarer.
#[derive(Clone, Copy)]
pub struct Round {
    pub middle: Vec3,
    pub half: Vec3,
    pub square: f32,
    pub upright: f32,
}

fn power(x: f32, p: f32) -> f32 {
    x.signum() * x.abs().powf(p)
}

impl Round {
    /// How far across it is at `y` over its middle, of its widest.
    fn width(&self, y: f32) -> f32 {
        (1.0 - (y / self.half.y).abs().powf(self.upright)).max(0.0).powf(1.0 / self.upright)
    }

    /// Which way its surface faces at `p`, from its middle.
    fn faces(&self, p: Vec3) -> Vec3 {
        let how_far = |p: Vec3| {
            let q = (p / self.half).abs();
            (q.x.powf(self.square) + q.z.powf(self.square)).powf(self.upright / self.square) + q.y.powf(self.upright)
        };
        let e = 1e-3;
        let along = |d: Vec3| how_far(p + d * e) - how_far(p - d * e);
        Vec3::new(along(Vec3::X), along(Vec3::Y), along(Vec3::Z)).normalize_or(Vec3::Z)
    }

    /// The front of it, `out` in front: at `x` to its left and `y` over its middle.
    pub fn front(&self, x: f32, y: f32, out: f32) -> Vec3 {
        let k = self.width(y);
        let (a, b) = (self.half.x * k + out, self.half.z * k + out);
        let z = b * (1.0 - (x / a).abs().powf(self.square)).max(0.0).powf(1.0 / self.square);
        self.middle + Vec3::new(x, y, z)
    }

    /// Its surface `out` further out, `degrees` round from its front towards its left, `y` over
    /// its middle.
    pub fn round(&self, degrees: f32, y: f32, out: f32) -> Vec3 {
        let k = self.width(y);
        let (a, b) = (self.half.x * k + out, self.half.z * k + out);
        let (s, c) = degrees.to_radians().sin_cos();
        let r = (s.abs().powf(self.square) + c.abs().powf(self.square)).powf(-1.0 / self.square);
        self.middle + Vec3::new(a * s * r, y, b * c * r)
    }

    /// Its crown, as far from its middle as `edge` of its half: laid as a floor is, for in a ring
    /// so small the cubes would leave gaps between them.
    fn crown(&self, edge: f32, size: f32, vary: f32, wobble: f32, push: f32) -> Vec<Cube> {
        let (a, b) = (self.half.x * edge, self.half.z * edge);
        // As many each way as leave them nearest to `size` and to square.
        let off = |(i, j): &(usize, usize)| {
            let (w, d) = (2.0 * a / *i as f32, 2.0 * b / *j as f32);
            (w / size).ln().abs() + (d / size).ln().abs() + (w / d).ln().abs()
        };
        let (across, deep) = (1..6).flat_map(|i| (1..6).map(move |j| (i, j))).min_by(|p, q| off(p).total_cmp(&off(q))).expect("some");
        let (w, d) = (2.0 * a / across as f32, 2.0 * b / deep as f32);
        let mut out = Vec::new();
        for i in 0..across {
            for j in 0..deep {
                let (x, z) = ((i as f32 + 0.5) * w - a, (j as f32 + 0.5) * d - b);
                let far = ((x / self.half.x).abs().powf(self.square) + (z / self.half.z).abs().powf(self.square)).powf(1.0 / self.square);
                let p = Vec3::new(x, self.half.y * self.top(far), z);
                let mut dice = Dice::at(p);
                out.push(self.laid(p, Vec3::X, (w * d).sqrt() * (1.0 - vary * dice.roll()), wobble, push, &mut dice));
            }
        }
        out
    }

    /// How high its top is, `far` of the way from its middle to its side.
    fn top(&self, far: f32) -> f32 {
        (1.0 - far.min(1.0).powf(self.upright)).powf(1.0 / self.upright)
    }

    /// A cube in its surface at `p` (from its middle), its side along `left` as nearly as it can.
    fn laid(&self, p: Vec3, left: Vec3, size: f32, wobble: f32, push: f32, dice: &mut Dice) -> Cube {
        let out = self.faces(p);
        let left = (left - out * left.dot(out)).normalize_or(Vec3::X);
        let turn = Quat::from_mat3(&Mat3::from_cols(left, out.cross(left), out)) * dice.turn(wobble);
        Cube { at: self.middle + p - out * (size * 0.5 - push * dice.about()), size, turn: turn.normalize() }
    }

    /// Cubes about `size` large laid in rows round it, every second row half a cube along, and
    /// over them its crown.
    pub fn cubes(&self, size: f32, vary: f32, wobble: f32, push: f32) -> Vec<Cube> {
        const FINE: usize = 800;
        let (n, m) = (self.square, self.upright);
        // Up its side, by how long the way is.
        let side: Vec<(f32, f32)> = (0..=FINE)
            .map(|i| {
                let a = std::f32::consts::PI * (i as f32 / FINE as f32 - 0.5);
                (a.cos().max(0.0).powf(2.0 / m), self.half.y * power(a.sin(), 2.0 / m))
            })
            .collect();
        let mean = (self.half.x + self.half.z) * 0.5;
        let way = lengths(side.iter().map(|(r, y)| Vec3::new(r * mean, *y, 0.0)));
        let rows = ((way[FINE] / size).round() as usize).max(3);
        let mut out = Vec::new();
        let up = |row: f32| {
            let (k, f) = place_in(&way, row / rows as f32 * way[FINE]);
            (side[k].0 + (side[k + 1].0 - side[k].0) * f, side[k].1 + (side[k + 1].1 - side[k].1) * f)
        };
        for j in 0..rows - 1 {
            let (r, y) = up(j as f32 + 0.5);
            // Round it at that height, from its front.
            let ring: Vec<Vec3> = (0..=FINE)
                .map(|i| {
                    let (s, c) = (std::f32::consts::TAU * i as f32 / FINE as f32).sin_cos();
                    Vec3::new(self.half.x * r * power(s, 2.0 / n), y, self.half.z * r * power(c, 2.0 / n))
                })
                .collect();
            let way = lengths(ring.iter().copied());
            let count = ((way[FINE] / size).round() as usize).max(1);
            for i in 0..count {
                let along = (i as f32 + if j % 2 == 1 { 0.5 } else { 0.0 }) * way[FINE] / count as f32;
                let (k, f) = place_in(&way, along % way[FINE]);
                let p = ring[k].lerp(ring[k + 1], f);
                let mut dice = Dice::at(p);
                let s = size.min(way[FINE] / count as f32) * (1.0 - vary * dice.roll());
                out.push(self.laid(p, Vec3::Y.cross(self.faces(p)), s, wobble, push, &mut dice));
            }
        }
        out.extend(self.crown(up((rows - 1) as f32).0, size, vary, wobble, push));
        out
    }
}

/// How far along each point of a line is.
fn lengths(points: impl Iterator<Item = Vec3>) -> Vec<f32> {
    let mut out = Vec::new();
    let (mut last, mut sum) = (None, 0.0);
    for p in points {
        sum += last.map_or(0.0, |l: Vec3| l.distance(p));
        last = Some(p);
        out.push(sum);
    }
    out
}

/// Between which two points of a line `at` along it is, and how far between them.
fn place_in(way: &[f32], at: f32) -> (usize, f32) {
    let k = way.partition_point(|l| *l <= at).saturating_sub(1).min(way.len() - 2);
    (k, ((at - way[k]) / (way[k + 1] - way[k]).max(1e-9)).clamp(0.0, 1.0))
}

/// A cube near `q` broken into small ones on its outer side: surely within `near`, never past
/// `far`.
pub fn broken(cubes: Vec<Cube>, q: Vec3, near: f32, far: f32, seed: u64) -> Vec<Cube> {
    let mut dice = Dice::new(seed);
    let mut out = Vec::new();
    for c in cubes {
        let d = from_corner(c.at, q);
        if dice.roll() > ((far - d) / (far - near)).clamp(0.0, 1.0) {
            out.push(c);
            continue;
        }
        let half = c.size * 0.5;
        for x in [-1.0, 1.0] {
            for y in [-1.0, 1.0] {
                for z in [1.0, -1.0] {
                    // The inner ones only close to the corner, where the head is open.
                    if z < 0.0 && d > near * 1.3 {
                        continue;
                    }
                    out.push(Cube { at: c.at + c.turn * Vec3::new(x, y, z) * half * 0.51, size: half, turn: (c.turn * dice.turn(0.03)).normalize() });
                }
            }
        }
    }
    out
}

/// How far a cube is from the open corner of the head, its depth counting for less.
pub fn from_corner(at: Vec3, corner: Vec3) -> f32 {
    ((at - corner) * Vec3::new(1.0, 1.0, 0.8)).length()
}

/// Loose cubes moved apart until none is in another, nor in the `still` ones.
pub fn apart(cubes: &mut [Cube], still: &[Cube]) {
    const ROOM: f32 = 0.66;
    for _ in 0..60 {
        let moves: Vec<Vec3> = cubes
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let push = |o: &Cube, room: f32, share: f32| {
                    let d = c.at - o.at;
                    let l = d.length().max(1e-6);
                    d / l * ((c.size + o.size) * room - l).max(0.0) * share
                };
                let mut m = Vec3::ZERO;
                for (j, o) in cubes.iter().enumerate() {
                    if i != j {
                        m += push(o, ROOM, 0.5);
                    }
                }
                for o in still {
                    m += push(o, ROOM * 0.92, 1.0);
                }
                m.clamp(Vec3::splat(-0.02), Vec3::splat(0.02))
            })
            .collect();
        for (c, m) in cubes.iter_mut().zip(moves) {
            c.at += m;
        }
    }
}

/// How a corner of a mesh hangs from the joints of its skin.
pub type Hang = ([u16; 4], [f32; 4]);

/// Hung from one joint alone.
pub fn on(joint: usize) -> Hang {
    ([joint as u16, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])
}

/// A surface being made.
#[derive(Default)]
pub struct Mesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub colors: Vec<[f32; 4]>,
    pub hangs: Vec<Hang>,
    pub indices: Vec<u32>,
}

/// How round a cube's edges are, of its size, and how much smaller than its place it is.
const EDGE: f32 = 0.20;
const GAP: f32 = 0.075;

impl Mesh {
    fn push(&mut self, p: Vec3, n: Vec3, (color, pale): (Vec3, f32), hang: Hang) -> u32 {
        self.positions.push(p);
        self.normals.push(n);
        self.colors.push(shown(color, pale));
        self.hangs.push(hang);
        self.positions.len() as u32 - 1
    }

    /// A triangle, wound to face as its corners' normals do.
    fn face(&mut self, a: u32, b: u32, c: u32) {
        let p = |i: u32| self.positions[i as usize];
        let n = |i: u32| self.normals[i as usize];
        let way = (p(b) - p(a)).cross(p(c) - p(a));
        let out = way.dot(n(a) + n(b) + n(c)) >= 0.0;
        self.indices.extend_from_slice(&if out { [a, b, c] } else { [a, c, b] });
    }

    fn four(&mut self, a: u32, b: u32, c: u32, d: u32) {
        self.face(a, b, c);
        self.face(a, c, d);
    }

    /// A cube with round edges, of one colour, its edges paler. Each corner is three points, one
    /// to a face, with that face's way: the light runs round the edge between them, and the
    /// whole cube is 24 points. A `fine` one has the edge's own line too, 56 points: for the
    /// large cubes, whose outline would show the corner cut off.
    pub fn cube(&mut self, c: &Cube, color: Vec3, hang: Hang, fine: bool) {
        let half = c.size * (1.0 - GAP) * 0.5;
        let r = c.size * (1.0 - GAP) * EDGE;
        let sign = |k: usize, axis: usize| if k >> axis & 1 == 1 { 1.0 } else { -1.0 };
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        // For each corner: its three faces' points, then (fine) its three edges' and its tip.
        let mut at = [[0u32; 7]; 8];
        for (k, corner) in at.iter_mut().enumerate() {
            let inner = Vec3::new(sign(k, 0), sign(k, 1), sign(k, 2)) * (half - r);
            let mut point = |way: Vec3, pale: f32| self.push(c.at + c.turn * (inner + way.normalize() * r), c.turn * way.normalize(), (color, pale), hang);
            for a in 0..3 {
                corner[a] = point(axes[a] * sign(k, a), 0.0);
            }
            if fine {
                for a in 0..3 {
                    let b = (a + 1) % 3;
                    corner[3 + a] = point(axes[a] * sign(k, a) + axes[b] * sign(k, b), 0.10);
                }
                corner[6] = point(inner, 0.16);
            }
        }
        for a in 0..3 {
            let (b, d) = ((a + 1) % 3, (a + 2) % 3);
            for s in 0..2 {
                // The face across axis `a`, and the edge along `a` between the faces of the others.
                let f = |i: usize, j: usize| s << a | i << b | j << d;
                self.four(at[f(0, 0)][a], at[f(1, 0)][a], at[f(1, 1)][a], at[f(0, 1)][a]);
                let e = |i: usize| i << a | s << b;
                for t in 0..2 {
                    let (one, two) = (e(0) | t << d, e(1) | t << d);
                    if fine {
                        // The edge's line between faces `b` and `d` is each corner's `3 + b`.
                        self.four(at[one][b], at[two][b], at[two][3 + b], at[one][3 + b]);
                        self.four(at[one][3 + b], at[two][3 + b], at[two][d], at[one][d]);
                    } else {
                        self.four(at[one][b], at[two][b], at[two][d], at[one][d]);
                    }
                }
            }
        }
        for c in at {
            if fine {
                for a in 0..3 {
                    self.four(c[a], c[3 + a], c[6], c[3 + (a + 2) % 3]);
                }
            } else {
                self.face(c[0], c[1], c[2]);
            }
        }
    }

    /// The light inside: a smooth body `inset` under the surface of `r`.
    pub fn light(&mut self, r: &Round, inset: f32, hang: Hang) {
        const AROUND: usize = 28;
        const UP: usize = 14;
        let half = r.half - Vec3::splat(inset);
        let inner = Round { half, ..*r };
        let first = self.positions.len() as u32;
        for j in 0..=UP {
            let (sy, cy) = (std::f32::consts::PI * (j as f32 / UP as f32 - 0.5)).sin_cos();
            let k = cy.max(0.0).powf(2.0 / r.upright);
            for i in 0..=AROUND {
                let (s, c) = (std::f32::consts::TAU * i as f32 / AROUND as f32).sin_cos();
                let p = Vec3::new(half.x * k * power(s, 2.0 / r.square), half.y * power(sy, 2.0 / r.upright), half.z * k * power(c, 2.0 / r.square));
                self.push(r.middle + p, inner.faces(p + Vec3::splat(1e-5)), (mark(across(p.x)), 0.30), hang);
            }
        }
        for j in 0..UP as u32 {
            for i in 0..AROUND as u32 {
                let k = first + j * (AROUND as u32 + 1) + i;
                self.four(k, k + 1, k + AROUND as u32 + 2, k + AROUND as u32 + 1);
            }
        }
    }

    /// A wire along `points`, `thick` from its middle; `closed` into a ring, else with round ends.
    pub fn wire(&mut self, points: &[Vec3], thick: f32, closed: bool, color: Vec3, hang: Hang) {
        const SIDES: usize = 8;
        let n = points.len();
        let way = |i: usize| {
            let (a, b) = if closed { (points[(i + n - 1) % n], points[(i + 1) % n]) } else { (points[i.saturating_sub(1)], points[(i + 1).min(n - 1)]) };
            (b - a).normalize_or(Vec3::X)
        };
        // Its sections: a middle, how thick, and which way it goes; an end rounded by two more.
        let mut rows: Vec<(Vec3, f32, Vec3, f32)> = Vec::new();
        for (i, p) in points.iter().enumerate() {
            let w = way(i);
            if !closed && i == 0 {
                rows.push((*p - w * thick, 0.05, w, -1.0));
                rows.push((*p - w * thick * 0.7, 0.71, w, -0.7));
            }
            rows.push((*p, 1.0, w, 0.0));
            if !closed && i + 1 == n {
                rows.push((*p + w * thick * 0.7, 0.71, w, 0.7));
                rows.push((*p + w * thick, 0.05, w, 1.0));
            }
        }
        let first = self.positions.len() as u32;
        let mut side = Vec3::ZERO;
        for (p, k, w, lean) in &rows {
            side = (if side == Vec3::ZERO { w.any_orthonormal_vector() } else { side - *w * side.dot(*w) }).normalize_or(w.any_orthonormal_vector());
            let up = w.cross(side);
            for j in 0..SIDES {
                let (s, c) = (std::f32::consts::TAU * j as f32 / SIDES as f32).sin_cos();
                let d = side * c + up * s;
                self.push(*p + d * thick * *k, (d + *w * *lean).normalize(), (color, 0.0), hang);
            }
        }
        let count = rows.len();
        for i in 0..if closed { count } else { count - 1 } {
            // Closed, its last section meets its first where the turning along it left it.
            let next = (i + 1) % count;
            let shift = if closed && next == 0 { self.nearest(first + (i * SIDES) as u32, first, SIDES) } else { 0 };
            for j in 0..SIDES {
                let a = first + (i * SIDES + j) as u32;
                let b = first + (i * SIDES + (j + 1) % SIDES) as u32;
                let c = first + (next * SIDES + (j + 1 + shift) % SIDES) as u32;
                let d = first + (next * SIDES + (j + shift) % SIDES) as u32;
                self.four(a, b, c, d);
            }
        }
    }

    /// Which of `count` points from `ring` is the nearest to `p`.
    fn nearest(&self, p: u32, ring: u32, count: usize) -> usize {
        let at = self.positions[p as usize];
        (0..count).min_by(|a, b| self.positions[ring as usize + a].distance(at).total_cmp(&self.positions[ring as usize + b].distance(at))).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many triangles face the other way from their corners' normals.
    fn inwards(m: &Mesh) -> usize {
        m.indices
            .chunks_exact(3)
            .filter(|t| {
                let (a, b, c) = (m.positions[t[0] as usize], m.positions[t[1] as usize], m.positions[t[2] as usize]);
                let n = (b - a).cross(c - a);
                n.length() > 1e-9 && n.dot(m.normals[t[0] as usize] + m.normals[t[1] as usize] + m.normals[t[2] as usize]) < 0.0
            })
            .count()
    }

    /// The volume a closed surface holds: right only when it is closed and faces outwards.
    fn volume(m: &Mesh) -> f32 {
        m.indices.chunks_exact(3).map(|t| m.positions[t[0] as usize].dot(m.positions[t[1] as usize].cross(m.positions[t[2] as usize])) / 6.0).sum()
    }

    #[test]
    fn a_cube_is_closed_and_faces_outwards() {
        for (fine, points, faces, least) in [(false, 24, 44, 0.60), (true, 56, 108, 0.68)] {
            let mut m = Mesh::default();
            m.cube(&Cube::turned(Vec3::ZERO, 1.0, Quat::from_rotation_y(0.4)), mark(0.5), on(0), fine);
            assert_eq!((m.positions.len(), m.indices.len() / 3), (points, faces));
            assert_eq!(inwards(&m), 0);
            let v = volume(&m);
            assert!(v > least && v < (1.0f32 - GAP).powi(3), "{v}");
        }
    }

    #[test]
    fn a_wire_and_the_light_inside_face_outwards() {
        let mut m = Mesh::default();
        let ring: Vec<Vec3> = (0..24).map(|i| (std::f32::consts::TAU * i as f32 / 24.0).sin_cos()).map(|(s, c)| Vec3::new(c, s, 0.2 * s * s)).collect();
        m.wire(&ring, 0.1, true, Vec3::ONE, on(0));
        m.wire(&[Vec3::ZERO, Vec3::X, Vec3::new(2.0, 0.5, 0.0)], 0.1, false, Vec3::ONE, on(0));
        assert_eq!(inwards(&m), 0);
        let mut m = Mesh::default();
        m.light(&Round { middle: Vec3::ZERO, half: Vec3::new(0.27, 0.20, 0.20), square: 3.5, upright: 3.3 }, 0.05, on(0));
        assert_eq!(inwards(&m), 0);
    }

    #[test]
    fn cubes_round_a_shape_are_on_it_and_even() {
        let r = Round { middle: Vec3::new(0.0, 0.64, 0.0), half: Vec3::new(0.268, 0.202, 0.206), square: 3.5, upright: 3.3 };
        let all = r.cubes(0.108, 0.07, 0.022, 0.007);
        assert!((60..120).contains(&all.len()), "{}", all.len());
        for c in &all {
            // Its outer face near the surface, whichever way it is turned.
            let p = c.at + c.turn * Vec3::Z * c.size * 0.5 - r.middle;
            let q = (p / r.half).abs();
            let k = (q.x.powf(r.square) + q.z.powf(r.square)).powf(r.upright / r.square) + q.y.powf(r.upright);
            assert!((k - 1.0).abs() < 0.35, "{k} at {p}");
            // And one like it on the other side.
            assert!(all.iter().any(|o| (o.at * Vec3::new(-1.0, 1.0, 1.0)).distance(c.at) < 0.004), "{}", c.at);
        }
    }
}
