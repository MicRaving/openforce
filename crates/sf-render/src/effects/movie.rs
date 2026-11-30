// SPDX-License-Identifier: GPL-3.0-or-later
//! Movies: the per-particle animation tracks an effect object plays (EFFECT-01-03..07).
//!
//! A movie (`CDrwParticleMovie`) has a particle count and a list of tracks. Every track maps
//! the effect's clock to a parameter `t` by its *timing* (range, play mode, path, dimension and
//! trail) and then applies `t`: a rotation, a translation or a scale of the particle's frame,
//! a colour, a target colour, a particle-count factor or a pick among the elements. The
//! transform tracks of a particle are applied last to first, each one *before* what the later
//! ones built, so a movie reads top to bottom as nested frames: `Rotation`, then `Translation`
//! moves along the rotated axis.

/// An index into [`super::library::EffectLibrary::tracks`].
pub type TrackId = usize;

/// How a track's parameter runs outside `0..=1` (`kDrwPlay*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Play {
    /// Past the end the track is off.
    Once,
    /// Wraps to the start.
    Looped,
    /// Runs back and forth.
    Bounce,
    /// Holds at the ends (also before the start).
    #[default]
    Clamped,
    /// Runs on unbounded.
    Stretched,
    /// Runs on unbounded.
    Continuous,
}

impl Play {
    pub fn from_number(n: f64) -> Play {
        match n as i64 {
            0 => Play::Once,
            1 => Play::Looped,
            2 => Play::Bounce,
            3 => Play::Clamped,
            4 => Play::Stretched,
            5 => Play::Continuous,
            _ => Play::Looped,
        }
    }
}

/// The curve a track's parameter follows (`kDrwPath*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Linear,
    /// `0.5 - cos(pi t) / 2`.
    Cosine,
    /// `t + sin(2 pi t) / 4`.
    Sine,
    /// `t^2`.
    Parabola,
    /// `2t - t^2`.
    NegParabola,
    /// A hashed value per hundredth of `t`.
    Random,
}

impl Shape {
    pub fn from_number(n: f64) -> Shape {
        match n as i64 {
            1 => Shape::Cosine,
            2 => Shape::Sine,
            3 => Shape::Parabola,
            4 => Shape::NegParabola,
            5 => Shape::Random,
            _ => Shape::Linear,
        }
    }
}

/// What a track's clock counts (`kDrwDim*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dim {
    /// Seconds since the effect began.
    #[default]
    Time,
    /// The particle's index over the particle count.
    Particle,
    /// The effect's power (`0..=1`).
    Power,
    /// Seconds to the effect's end (`<= 0`).
    TimeToEnd,
    /// The effect's progress from begin to end (`0..=1`).
    TimeScaled,
    /// The clock itself.
    TimeAbsolute,
    /// A value hashed from the clock.
    Random,
    /// The size of the effect's target figure.
    TargetSize,
    /// The owner's colour (a colour track only).
    Player,
}

impl Dim {
    pub fn from_number(n: f64) -> Dim {
        match n as i64 {
            1 => Dim::Particle,
            2 => Dim::Power,
            3 => Dim::TimeToEnd,
            4 => Dim::TimeScaled,
            5 => Dim::TimeAbsolute,
            6 => Dim::Random,
            7 => Dim::TargetSize,
            8 => Dim::Player,
            _ => Dim::Time,
        }
    }

    /// Whether the clock is a time, so a trail shifts it.
    fn is_time(self) -> bool {
        matches!(
            self,
            Dim::Time | Dim::TimeToEnd | Dim::TimeScaled | Dim::TimeAbsolute
        )
    }
}

/// How far each particle is ahead on a time clock.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Trail {
    #[default]
    Off,
    /// Particle `i` of `n` is `range * k * i / n` ahead.
    Constant(f32),
    /// As `Constant`, with `k` the value of a float track.
    Variable(TrackId),
}

/// A track's timing (`SetRangeAndModes`, `SetTrail*`, `SetPath`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    pub start: f32,
    pub end: f32,
    pub play: Play,
    pub shape: Shape,
    pub dim: Dim,
    pub trail: Trail,
    /// A path table that replaces the shape.
    pub table: Option<TrackId>,
}

impl Default for Timing {
    /// The engine's defaults for a new track: range `0..1`, clamped, linear, on the clock.
    fn default() -> Self {
        Timing {
            start: 0.0,
            end: 1.0,
            play: Play::Clamped,
            shape: Shape::Linear,
            dim: Dim::Time,
            trail: Trail::Off,
            table: None,
        }
    }
}

/// A rotation's way between its two angles (`SetAxisAndAngles`' direction).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Spin {
    /// Direction < 0: always the far way round (a full turn for `0..360`).
    #[default]
    Far,
    /// Direction 0: the short way.
    Near,
    /// Direction > 0: as the quaternions stand.
    AsIs,
}

/// A unit quaternion `[w, x, y, z]`.
pub type Quat4 = [f32; 4];

/// What a track does with its parameter.
#[derive(Clone, Debug, PartialEq)]
pub enum TrackKind {
    Rotation {
        from: Quat4,
        to: Quat4,
        spin: Spin,
    },
    Translation {
        from: [f32; 3],
        to: [f32; 3],
    },
    Scale {
        from: [f32; 3],
        to: [f32; 3],
    },
    Colour {
        from: [f32; 4],
        to: [f32; 4],
    },
    /// A trail amount, a particle-count factor, a global trail.
    Float {
        from: f32,
        to: f32,
    },
    /// A path table: `(t, value)` points, sorted by `t`.
    Table {
        points: Vec<(f32, f32)>,
    },
    /// Picks one element of the object.
    Choose,
    /// A sound cue (`AddSound`): the `DrwSound.lua` number of the cue it plays.
    Sound {
        id: u32,
    },
    /// A mesh animation: carried, not drawn.
    Other,
}

/// One track.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub kind: TrackKind,
    pub timing: Timing,
}

impl Track {
    pub fn new(kind: TrackKind) -> Track {
        Track {
            kind,
            timing: Timing::default(),
        }
    }
}

/// A movie: the particle count and the tracks by role.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Movie {
    pub particles: u16,
    /// The transform tracks in the order the script added them.
    pub transforms: Vec<TrackId>,
    /// A movie holds one of each of these; a second one replaces the first.
    pub colour: Option<TrackId>,
    pub target_colour: Option<TrackId>,
    pub numbers: Option<TrackId>,
    pub choose: Option<TrackId>,
    /// The global trail (`EffectGlobalTrail`, 0x008AD060): each particle takes the object's
    /// position from an earlier moment (EFFECT-01-14).
    pub global_trail: Option<TrackId>,
    /// The seconds of that earlier moment the movie keeps (`SetGlobalTrailTime`, 0x008ADD50:
    /// movie `+0x34`); the position history is trimmed to this. 0 keeps none.
    pub global_trail_seconds: f32,
    /// The sound cues the movie adds (`AddSound`), in script order.
    pub sounds: Vec<TrackId>,
}

/// The effect's state a track's clock reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// The clock, seconds.
    pub now: f32,
    /// When the effect began and ends, seconds.
    pub begin: f32,
    pub end: f32,
    /// `0..=1`.
    pub power: f32,
    pub index: u16,
    pub count: u16,
    /// The target figure's size.
    pub size: f32,
    /// The object's random seed (EFFECT-01-05).
    pub seed: f32,
}

/// The engine's value hash (0x0086C020): `x` in steps of 1/32767 through the generator
/// `n * 0xC1C64E6D + 0x00BC614E`, the 15 bits above bit 16, over 32767.
pub fn hash01(x: f32) -> f32 {
    let n = round_down(x * 32767.0) as u32;
    let r = (n.wrapping_mul(0xC1C6_4E6D).wrapping_add(0x00BC_614E) >> 16) & 0x7FFF;
    r as f32 / 32767.0
}

/// The engine's "integer part": `x - 0.5` rounded to nearest even (the FPU's default), which is
/// `floor(x)` except on exact integers in some cases.
fn round_down(x: f32) -> i32 {
    let r = (x - 0.499_999_88).round_ties_even();
    if r.is_finite() {
        r.clamp(i32::MIN as f32, i32::MAX as f32) as i32
    } else {
        0
    }
}

fn frac(x: f32) -> f32 {
    x - round_down(x) as f32
}

/// The tracks a movie's tracks may refer to.
pub trait Tracks {
    fn track(&self, id: TrackId) -> Option<&Track>;
}

impl Tracks for [Track] {
    fn track(&self, id: TrackId) -> Option<&Track> {
        self.get(id)
    }
}

/// How far ahead of the clock particle `m.index` runs on a time clock (EFFECT-01-04 step 1):
/// `range * trail * i / n`, 0 for a clock that is not a time or a track without a trail.
pub fn clock_shift(tracks: &(impl Tracks + ?Sized), track: &Track, m: &Moment) -> f32 {
    let t = &track.timing;
    let range = t.end - t.start;
    let trail = match t.trail {
        Trail::Off => 0.0,
        Trail::Constant(k) => k,
        Trail::Variable(id) => tracks.track(id).map_or(0.0, |v| float_value(tracks, v, m)),
    };
    let count = f32::from(m.count.max(1));
    if t.dim.is_time() && t.trail != Trail::Off {
        range * trail / count * f32::from(m.index)
    } else {
        0.0
    }
}

/// A track's parameter at `m`, or a negative value when the track is off (EFFECT-01-04).
pub fn parameter(tracks: &(impl Tracks + ?Sized), track: &Track, m: &Moment) -> f32 {
    let t = &track.timing;
    let range = t.end - t.start;
    let inverse = if range != 0.0 { 1.0 / range } else { 0.0 };
    let ahead = clock_shift(tracks, track, m);
    let count = f32::from(m.count.max(1));
    let mut x = match t.dim {
        Dim::Time => m.now - m.begin + ahead,
        Dim::Particle => f32::from(m.index) / count,
        Dim::Power => m.power,
        Dim::TimeToEnd => (m.now - m.end + ahead).min(0.0),
        Dim::TimeScaled => {
            let span = m.end - m.begin;
            let age = m.now - m.begin;
            let p = if span > 0.0 {
                age / span
            } else if age > 0.0 {
                1.0
            } else {
                0.0
            };
            (p + ahead).clamp(0.0, 1.0)
        }
        Dim::TimeAbsolute => m.now + ahead,
        Dim::Random => hash01(m.seed + m.now),
        Dim::TargetSize => m.size,
        Dim::Player => 0.0,
    };
    if !x.is_finite() {
        return -1.0;
    }
    if x < t.start {
        if t.play != Play::Clamped {
            return -1.0;
        }
        x = t.start;
    }
    let mut u = (x - t.start) * inverse;
    if u > 1.0 {
        match t.play {
            Play::Once => return -1.0,
            Play::Looped => u = frac(u),
            Play::Bounce => {
                let f = frac(u * 0.5);
                u = if f > 0.5 { 2.0 * (1.0 - f) } else { 2.0 * f };
            }
            Play::Clamped => u = 1.0,
            Play::Stretched | Play::Continuous => {}
        }
    }
    if let Some(table) = t.table.and_then(|id| tracks.track(id)) {
        return table_value(table, u);
    }
    match t.shape {
        Shape::Linear => u,
        Shape::Cosine => 0.5 - (u * std::f32::consts::PI).cos() * 0.5,
        Shape::Sine => u + (2.0 * std::f32::consts::PI * u).sin() * 0.25,
        Shape::Parabola => u * u,
        Shape::NegParabola => 2.0 * u - u * u,
        Shape::Random => hash01((round_down(u * 100.0) as f32 + m.seed) / 100.0),
    }
}

/// A path table at `u` (0x0086B1C0): the table's own timing first (by default clamped to
/// `0..=1`), then straight lines between the points, from `(0, 0)` to the first and level after
/// the last.
fn table_value(table: &Track, u: f32) -> f32 {
    let TrackKind::Table { points } = &table.kind else {
        return u;
    };
    let t = &table.timing;
    let range = t.end - t.start;
    let mut x = u.max(t.start);
    x = if range != 0.0 {
        (x - t.start) / range
    } else {
        0.0
    };
    if x > 1.0 {
        x = match t.play {
            Play::Looped => frac(x),
            Play::Clamped => 1.0,
            _ => x,
        };
    }
    let (mut x0, mut y0) = (0.0f32, 0.0f32);
    for &(px, py) in points {
        if x < px {
            let span = px - x0;
            return if span != 0.0 {
                (x - x0) / span * (py - y0) + y0
            } else {
                py
            };
        }
        (x0, y0) = (px, py);
    }
    // Past the last point the line runs level to (1, last value).
    y0
}

/// A float track's value: its range at the parameter, which is used as it comes (0x0086B2B0).
pub fn float_value(tracks: &(impl Tracks + ?Sized), track: &Track, m: &Moment) -> f32 {
    let t = parameter(tracks, track, m);
    match track.kind {
        TrackKind::Float { from, to } => from * (1.0 - t) + to * t,
        _ => t,
    }
}

/// A colour track's colour: like a float track, the parameter is used even when it is off.
pub fn colour_value(tracks: &(impl Tracks + ?Sized), track: &Track, m: &Moment) -> [f32; 4] {
    let t = parameter(tracks, track, m);
    match track.kind {
        TrackKind::Colour { from, to } => {
            let mut c = [0.0; 4];
            for (i, c) in c.iter_mut().enumerate() {
                let (a, b) = (
                    from.get(i).copied().unwrap_or(1.0),
                    to.get(i).copied().unwrap_or(1.0),
                );
                *c = a * (1.0 - t) + b * t;
            }
            c
        }
        _ => [1.0; 4],
    }
}

/// A particle's frame: the position and the three rows of the linear part (game space, z up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub pos: [f32; 3],
    pub rows: [[f32; 3]; 3],
}

impl Frame {
    pub const IDENTITY: Frame = Frame {
        pos: [0.0; 3],
        rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    };

    pub fn at(pos: [f32; 3]) -> Frame {
        Frame {
            pos,
            ..Frame::IDENTITY
        }
    }

    /// Turned by `yaw` radians about the vertical, counter-clockwise seen from above.
    pub fn turned(pos: [f32; 3], yaw: f32) -> Frame {
        let (s, c) = yaw.sin_cos();
        Frame {
            pos,
            rows: [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]],
        }
    }

    /// `self` applied after `inner`: `self * inner`.
    pub fn then(&self, inner: &Frame) -> Frame {
        let [a0, a1, a2] = self.rows;
        let [b0, b1, b2] = inner.rows;
        let row = |a: [f32; 3]| {
            let [x, y, z] = a;
            [
                x * b0[0] + y * b1[0] + z * b2[0],
                x * b0[1] + y * b1[1] + z * b2[1],
                x * b0[2] + y * b1[2] + z * b2[2],
            ]
        };
        Frame {
            pos: self.point(inner.pos),
            rows: [row(a0), row(a1), row(a2)],
        }
    }

    /// The linear part `l` applied before this frame's own: rows and position both pass
    /// through `l` (`L * self`).
    fn pre_linear(&mut self, l: &[[f32; 3]; 3]) {
        let lin = Frame {
            pos: [0.0; 3],
            rows: *l,
        };
        *self = lin.then(self);
    }

    /// A point of the frame's space in the parent space.
    pub fn point(&self, p: [f32; 3]) -> [f32; 3] {
        let [x, y, z] = p;
        let [r0, r1, r2] = self.rows;
        let dot = |r: [f32; 3]| r[0] * x + r[1] * y + r[2] * z;
        [
            self.pos[0] + dot(r0),
            self.pos[1] + dot(r1),
            self.pos[2] + dot(r2),
        ]
    }

    /// The length of local axis `j` (column `j` of the linear part). The engine keeps its
    /// matrices as rows of axes (row vectors), so its "first row" is this frame's x axis: a
    /// billboard's width is axis 0's length, its height axis 2's.
    pub fn axis_length(&self, j: usize) -> f32 {
        let c = |r: usize| {
            self.rows
                .get(r)
                .and_then(|row| row.get(j))
                .copied()
                .unwrap_or(0.0)
        };
        (c(0) * c(0) + c(1) * c(1) + c(2) * c(2)).sqrt()
    }

    /// The frame's heading about the vertical, radians counter-clockwise from north (EFFECT-01-06b):
    /// the turn of its y axis in the ground plane, `atan2(-y.x, y.y)` - or, when the y axis stands
    /// straight up or down (its z component reaches 1 in size), of its z axis, `atan2(z.x, -z.y)`.
    /// The axes are taken as they are, scale included, as 0x005E8270 reads them.
    pub fn heading(&self) -> f32 {
        let y = self.axis(1);
        if y[2].abs() >= 1.0 {
            let z = self.axis(2);
            z[0].atan2(-z[1])
        } else {
            (-y[0]).atan2(y[1])
        }
    }

    /// Local axis `j` in the parent space.
    pub fn axis(&self, j: usize) -> [f32; 3] {
        let c = |r: usize| {
            self.rows
                .get(r)
                .and_then(|row| row.get(j))
                .copied()
                .unwrap_or(0.0)
        };
        [c(0), c(1), c(2)]
    }

    /// The rotation taken out, each axis keeping its length (`kDrwCsWorld`,
    /// `kDrwCsResetRotation`).
    pub fn unrotated(&self) -> Frame {
        let mut out = Frame::at(self.pos);
        for j in 0..3 {
            if let Some(v) = out.rows.get_mut(j).and_then(|row| row.get_mut(j)) {
                *v = self.axis_length(j);
            }
        }
        out
    }
}

/// The rotation of a quaternion as matrix rows.
pub fn quat_rows(q: Quat4) -> [[f32; 3]; 3] {
    let [w, x, y, z] = q;
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// The quaternion of `angle` radians about `axis` (0x005E6BF0 wraps the angle into `-pi..pi`,
/// 0x005EBCB0 builds the quaternion).
pub fn axis_angle(axis: [f32; 3], angle: f32) -> Quat4 {
    use std::f32::consts::PI;
    let mut a = angle;
    if a.abs() >= PI {
        if a.abs() >= 2.0 * PI {
            a -= round_down(a / (2.0 * PI)) as f32 * 2.0 * PI;
        }
        if a < -PI {
            a += 2.0 * PI;
        } else if a >= PI {
            a -= 2.0 * PI;
        }
    }
    let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let (s, c) = (a * 0.5).sin_cos();
    let k = if len > 0.0 { s / len } else { 0.0 };
    [c, axis[0] * k, axis[1] * k, axis[2] * k]
}

/// The rotation between two quaternions at `t` (0x005EC110).
pub fn blend(a: Quat4, b: Quat4, t: f32, spin: Spin) -> Quat4 {
    let dist = |s: f32| {
        a.iter()
            .zip(b)
            .map(|(x, y)| {
                let d = x + s * y;
                d * d
            })
            .sum::<f32>()
    };
    let flip = match spin {
        Spin::Far => true,
        Spin::Near => dist(1.0) < dist(-1.0),
        Spin::AsIs => false,
    };
    let b = if flip { b.map(|v| -v) } else { b };
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let mut out;
    if dot + 1.0 <= 1e-6 {
        // Opposite: through the quaternion at right angles to `a`.
        use std::f32::consts::FRAC_PI_2;
        let s0 = ((1.0 - t) * FRAC_PI_2).sin();
        let s1 = (t * FRAC_PI_2).sin();
        out = [
            a[3],
            a[1] * s0 - a[2] * s1,
            a[2] * s0 + a[1] * s1,
            a[3] * s0 - a[0] * s1,
        ];
    } else {
        let (w0, w1) = if 1.0 - dot <= 1e-6 {
            (1.0 - t, t)
        } else {
            let theta = dot.clamp(-1.0, 1.0).acos();
            let s = theta.sin();
            (((1.0 - t) * theta).sin() / s, (theta * t).sin() / s)
        };
        out = [0.0; 4];
        for ((o, x), y) in out.iter_mut().zip(a).zip(b) {
            *o = x * w0 + y * w1;
        }
    }
    let n = out.iter().map(|v| v * v).sum::<f32>();
    if !(-1.192_092_9e-7..=1.192_092_9e-7).contains(&n) {
        let k = 1.0 / n.sqrt();
        out = out.map(|v| v * k);
    }
    out
}

/// Apply a transform track at parameter `t` to `frame` (it goes before what `frame` holds).
pub fn apply(track: &Track, t: f32, frame: &mut Frame) {
    let lerp3 = |a: [f32; 3], b: [f32; 3]| {
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ]
    };
    match &track.kind {
        TrackKind::Translation { from, to } => {
            let d = lerp3(*from, *to);
            for (p, d) in frame.pos.iter_mut().zip(d) {
                *p += d;
            }
        }
        TrackKind::Scale { from, to } => {
            let s = lerp3(*from, *to);
            frame.pre_linear(&[[s[0], 0.0, 0.0], [0.0, s[1], 0.0], [0.0, 0.0, s[2]]]);
        }
        TrackKind::Rotation { from, to, spin } => {
            let q = blend(*from, *to, t, *spin);
            frame.pre_linear(&quat_rows(q));
        }
        _ => {}
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn moment(now: f32) -> Moment {
        Moment {
            now,
            begin: 0.0,
            end: 5.0,
            power: 1.0,
            index: 0,
            count: 1,
            size: 1.0,
            seed: 0.0,
        }
    }

    fn timed(timing: Timing) -> Track {
        Track {
            kind: TrackKind::Float { from: 0.0, to: 1.0 },
            timing,
        }
    }

    #[test]
    fn the_heading_is_the_y_axis_turn_about_the_vertical_or_the_z_axis_when_y_stands_up() {
        // 0x005E8270: atan2(-y.x, y.y) of the (scaled) y axis.
        for turn in [0.0f32, 0.7, -2.0, 3.0] {
            let mut f = Frame::at([1.0, 2.0, 3.0]);
            f.pre_linear(&[[0.2, 0.0, 0.0], [0.0, 0.2, 0.0], [0.0, 0.0, 2.0]]);
            f.pre_linear(&quat_rows(axis_angle([0.0, 0.0, 1.0], turn)));
            assert!(
                (f.heading() - turn).abs() < 1e-4,
                "turn {turn}: {}",
                f.heading()
            );
        }
        // A turn about y alone leaves the y axis where it was: heading 0.
        let mut f = Frame::IDENTITY;
        f.pre_linear(&quat_rows(axis_angle([0.0, 1.0, 0.0], 1.2)));
        assert!(f.heading().abs() < 1e-5);
        // The y axis straight up: the z axis gives the heading, atan2(z.x, -z.y). Axes as
        // columns: x = (1, 0, 0), y = (0, 0, 1), z = (0.6, -0.8, 0).
        let f = Frame {
            pos: [0.0; 3],
            rows: [[1.0, 0.0, 0.6], [0.0, 0.0, -0.8], [0.0, 1.0, 0.0]],
        };
        assert_eq!(f.axis(1), [0.0, 0.0, 1.0]);
        assert!(
            (f.heading() - 0.6f32.atan2(0.8)).abs() < 1e-5,
            "{}",
            f.heading()
        );
    }

    #[test]
    fn a_looped_track_wraps_and_a_clamped_one_holds() {
        let none: [Track; 0] = [];
        let looped = timed(Timing {
            end: 2.0,
            play: Play::Looped,
            ..Timing::default()
        });
        assert!((parameter(&none[..], &looped, &moment(1.0)) - 0.5).abs() < 1e-6);
        assert!((parameter(&none[..], &looped, &moment(3.0)) - 0.5).abs() < 1e-5);
        let clamped = timed(Timing {
            start: 1.0,
            end: 2.0,
            ..Timing::default()
        });
        assert_eq!(parameter(&none[..], &clamped, &moment(0.0)), 0.0);
        assert_eq!(parameter(&none[..], &clamped, &moment(9.0)), 1.0);
        let once = timed(Timing {
            play: Play::Once,
            ..Timing::default()
        });
        assert!(parameter(&none[..], &once, &moment(2.0)) < 0.0);
    }

    #[test]
    fn a_bounce_comes_back() {
        let none: [Track; 0] = [];
        let bounce = timed(Timing {
            play: Play::Bounce,
            ..Timing::default()
        });
        assert!((parameter(&none[..], &bounce, &moment(1.5)) - 0.5).abs() < 1e-5);
        assert!((parameter(&none[..], &bounce, &moment(1.75)) - 0.25).abs() < 1e-5);
    }

    #[test]
    fn a_fade_out_runs_over_the_last_seconds() {
        // FadeScale's out: start = -0.5, range 0.5, on the time to the end, clamped.
        let none: [Track; 0] = [];
        let fade = timed(Timing {
            start: -0.5,
            end: 0.0,
            dim: Dim::TimeToEnd,
            ..Timing::default()
        });
        assert_eq!(parameter(&none[..], &fade, &moment(1.0)), 0.0);
        assert!((parameter(&none[..], &fade, &moment(4.75)) - 0.5).abs() < 1e-5);
        assert_eq!(parameter(&none[..], &fade, &moment(5.0)), 1.0);
    }

    #[test]
    fn a_trail_spreads_the_particles_over_the_range() {
        let none: [Track; 0] = [];
        let trailed = timed(Timing {
            play: Play::Looped,
            trail: Trail::Constant(1.0),
            ..Timing::default()
        });
        let mut m = moment(0.25);
        m.count = 4;
        m.index = 2;
        assert!((parameter(&none[..], &trailed, &m) - 0.75).abs() < 1e-5);
    }

    #[test]
    fn a_full_turn_goes_round_once() {
        let a = axis_angle([0.0, 0.0, 1.0], 0.0);
        // The scripts' full turn: 360 degrees at their 6.28 / 360 per degree.
        let b = axis_angle([0.0, 0.0, 1.0], 628.0 / 100.0);
        let half = blend(a, b, 0.5, Spin::Far);
        // Half way is a half turn about z.
        assert!(half[0].abs() < 1e-2, "{half:?}");
        assert!((half[3].abs() - 1.0).abs() < 1e-2, "{half:?}");
        let quarter = quat_rows(blend(a, b, 0.25, Spin::Far));
        // A quarter turn counter-clockwise takes x to y.
        assert!((quarter[1][0] - 1.0).abs() < 2e-2, "{quarter:?}");
    }

    #[test]
    fn transforms_nest_in_listing_order() {
        // Rotation z by 90 degrees, then a translation along x: the particle ends on +y.
        let rot = Track::new(TrackKind::Rotation {
            from: axis_angle([0.0, 0.0, 1.0], std::f32::consts::FRAC_PI_2),
            to: axis_angle([0.0, 0.0, 1.0], std::f32::consts::FRAC_PI_2),
            spin: Spin::Near,
        });
        let mov = Track::new(TrackKind::Translation {
            from: [2.0, 0.0, 0.0],
            to: [2.0, 0.0, 0.0],
        });
        let mut f = Frame::IDENTITY;
        for track in [&rot, &mov].iter().rev() {
            apply(track, 0.0, &mut f);
        }
        assert!(
            f.pos[0].abs() < 1e-5 && (f.pos[1] - 2.0).abs() < 1e-5,
            "{f:?}"
        );
    }

    #[test]
    fn the_hash_is_the_engines_generator() {
        // n = 0: (0x00BC614E >> 16) & 0x7FFF = 0xBC.
        assert!((hash01(0.0) - 188.0 / 32767.0).abs() < 1e-7);
        let a = hash01(0.25);
        assert!((0.0..=1.0).contains(&a));
    }
}
