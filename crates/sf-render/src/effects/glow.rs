// SPDX-License-Identifier: GPL-3.0-or-later
//! **Effects as light** (ours, owner 2026-12-08; Lighting Extreme only,
//! RENDER-01-R36-xlight36-1): what an effect adds to the picture says what light it gives.
//!
//! Every adding part (the material modes `Additive`, `ONE_ONE` and the premultiplied one,
//! which adds its colour too: the portal's caustic plane) of every draw contributes its
//! texture's mean colour, times the draw's colour and alpha, times its area in world units. The
//! sum is the effect's **emission** (colour x units squared), its weighted middle the place the
//! light hangs. Effects whose data carries a light of its own keep that one and get none here.

use super::draw::{EffectArt, FxMesh, Part};
use super::eval::{evaluate, Draw, EffectInstance, Emitted, LightClass, LightDraw, Placement};
use super::library::{EffectLibrary, ObjectId};
use super::movie::Frame;
use crate::math::luminance;
use crate::scene::Blend;

/// The weakest emission (luminance, units squared) that gives a light.
pub const MIN_EMISSION: f32 = 0.07;
/// The light's brightness per square root of the emission.
pub const GAIN: f32 = 0.6;
/// The brightest derived light (the largest channel of its encoded colour).
pub const CAP: f32 = 1.0;
/// ...and its luminance is no more than the data's campfire light's (`LightMovie
/// color={0.8,0.5,0.2}`), so a white glow does not outshine a fire (RENDER-01-R37-xlight37-2).
pub const LUMA_CAP: f32 = 0.2126 * 0.8 + 0.7152 * 0.5 + 0.0722 * 0.2;
/// The dimmest: a glow worth a light is one that shows (a portal's, a corpse's loot).
pub const FLOOR: f32 = 0.3;
/// The reach (the data's units, before the Modern light's reach scale): this at no emission...
pub const REACH_BASE: f32 = 2.0;
/// ...this much more per square root of the emission...
pub const REACH_PER_ROOT: f32 = 1.0;
/// ...and never farther than this: one and a half times the human lantern's 3.1
/// (RENDER-01-R37-xlight37-2).
pub const REACH_MAX: f32 = 1.5 * 3.1;
/// A standing glow's light reaches the ground under it: at least this times its height above
/// its place, in world units (RENDER-01-R37-xlight37-3).
pub const HANG_REACH: f32 = 3.0;
/// The emission from which an effect's light also shows in the air (crate::xvolume).
pub const VOLUME_EMISSION: f32 = 1.5;
/// The share of a derived glow's light that also shows in the air: the effect's own adding
/// parts already glow there (RENDER-01-R37-xlight37-2).
pub const GLOW_AIR: f32 = 0.5;
/// The volume strength of a flame, whatever its emission.
pub const FLAME_VOLUME: f32 = 0.5;
/// The most any other fire shows in the air: a burning building is many fires side by side.
pub const FIRE_VOLUME: f32 = 0.2;
/// The most a column of light is stretched upwards.
pub const STRETCH_MAX: f32 = 3.0;
/// The effects that are haze, not a source: banks of fog the world lights, which give no light
/// of their own however much they add.
pub const HAZE: [&str; 3] = ["Fog", "FogForever", "MiniFog"];

/// Whether Lighting Extreme's effect lights and flames are on (the Modern light with its point
/// lights, as `EffectBatch::build` asks).
pub fn active() -> bool {
    crate::quality::extreme_lights() && super::draw::world_light_reach() > 1.0
}

/// What a set of draws adds to the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Emission {
    /// Colour (screen values) times area, world units squared.
    pub rgb: [f32; 3],
    /// Where it comes from: the draws' middle, weighted by their luminance (game space).
    pub centre: [f32; 3],
    /// The area of the adding parts, world units squared.
    pub area: f32,
    /// How much taller than wide the adding draws stand together (1..=[`STRETCH_MAX`]).
    pub stretch: f32,
}

impl Emission {
    /// The emission's luminance.
    pub fn power(&self) -> f32 {
        luminance(self.rgb)
    }

    /// How strongly the emission shows in the air (0 for a weak one).
    pub fn volume(&self) -> f32 {
        let power = self.power();
        if power >= VOLUME_EMISSION {
            (power.sqrt() / 3.0).min(1.0)
        } else {
            0.0
        }
    }

    /// The light this emission gives, hung at `pos`: the emission's own hue, a brightness and a
    /// reach that grow with the square root of its power. `None` for a faint one. The lighting
    /// lab's gain and clamp rows (`devtweak::Lab::GlowGain`, `GlowClamp`) scale the constants.
    pub fn light(&self, pos: [f32; 3]) -> Option<LightDraw> {
        use crate::devtweak::{lab, Lab};
        self.light_scaled(pos, lab(Lab::GlowGain), lab(Lab::GlowClamp))
    }

    /// [`Emission::light`] with the gain and the clamp (both the brightness cap and the
    /// luminance cap) multiplied by `gain` and `clamp` (1 = the constants).
    pub fn light_scaled(&self, pos: [f32; 3], gain: f32, clamp: f32) -> Option<LightDraw> {
        let power = self.power();
        if !(power.is_finite() && power >= MIN_EMISSION) {
            return None;
        }
        let root = power.sqrt();
        let most = self.rgb.iter().fold(0.0f32, |m, v| m.max(*v));
        if most <= 0.0 {
            return None;
        }
        let cap = CAP * clamp;
        let scale = (root * GAIN * gain).clamp(FLOOR.min(cap), cap) / most;
        let rgb = self.rgb.map(|v| v * scale);
        let over = (luminance(rgb) / (LUMA_CAP * clamp).max(1e-6)).max(1.0);
        let rgb = rgb.map(|v| v / over);
        Some(LightDraw {
            pos,
            range: (REACH_BASE + REACH_PER_ROOT * root).min(REACH_MAX),
            colour: [rgb[0], rgb[1], rgb[2], 1.0],
        })
    }
}

/// The light an instance derives from what it adds: the emission's own light at `pos` when
/// its class derives one (the effect's data carries no light atom) and the effect is no bank
/// of haze ([`HAZE`]). The one rule the renderer ([`super::draw`]) and the classification
/// census read, so the census cannot disagree with what is drawn.
pub fn derived_light(emission: &Emission, class: &LightClass, pos: [f32; 3]) -> Option<LightDraw> {
    if !class.derive || class.haze {
        return None;
    }
    emission.light(pos)
}

/// The area of a part's triangles, in mesh units squared: seen flat on the axes `plane`, or half
/// the surface (the side the eye sees) for a part drawn as a body.
fn area(part: &Part, plane: Option<(usize, usize)>) -> f32 {
    let at = |i: u32| part.positions.get(i as usize).copied();
    part.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|[a, b, c]| Some((at(*a)?, at(*b)?, at(*c)?)))
        .map(|(a, b, c)| {
            let e = |p: [f32; 3]| [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
            let (u, v) = (e(b), e(c));
            match plane {
                Some((i, j)) => {
                    let g = |p: [f32; 3], k: usize| p.get(k).copied().unwrap_or(0.0);
                    (g(u, i) * g(v, j) - g(u, j) * g(v, i)).abs() * 0.5
                }
                None => {
                    let n = [
                        u[1] * v[2] - u[2] * v[1],
                        u[2] * v[0] - u[0] * v[2],
                        u[0] * v[1] - u[1] * v[0],
                    ];
                    (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() * 0.25
                }
            }
        })
        .sum()
}

/// The box the adding draws stand in: the lowest and highest corner, game space.
#[derive(Clone, Copy)]
struct Bounds {
    lo: [f32; 3],
    hi: [f32; 3],
}

impl Bounds {
    fn take(&mut self, centre: [f32; 3], half: [f32; 3]) {
        for (((lo, hi), c), h) in self.lo.iter_mut().zip(&mut self.hi).zip(centre).zip(half) {
            *lo = lo.min(c - h);
            *hi = hi.max(c + h);
        }
    }

    fn stretch(&self) -> f32 {
        let side = |k: usize| {
            self.hi
                .get(k)
                .zip(self.lo.get(k))
                .map_or(0.0, |(h, l)| h - l)
        };
        let wide = side(0).max(side(1));
        if wide > 0.0 && side(2).is_finite() {
            (side(2) / wide).clamp(1.0, STRETCH_MAX)
        } else {
            1.0
        }
    }
}

/// The three areas `Part::areas` keeps.
pub(super) fn areas(part: &Part, plane: (usize, usize)) -> [f32; 3] {
    [
        area(part, Some(plane)),
        area(part, None),
        area(part, Some((0, 2))),
    ]
}

/// Add one draw's adding parts, each `rgb` times `size(part)` world units squared. Says
/// whether anything of it adds.
fn add(
    out: &mut Emission,
    weight: &mut f32,
    mesh: &FxMesh,
    colour: [f32; 4],
    centre: [f32; 3],
    size: impl Fn(&Part) -> f32,
) -> bool {
    let mut any = false;
    for part in &mesh.parts {
        if !matches!(
            part.blend,
            Blend::Additive | Blend::AddOne | Blend::Premultiplied
        ) {
            continue;
        }
        let alpha = (colour[3] * part.opacity).clamp(0.0, 1.0);
        let area = size(part);
        if !(alpha > 0.0 && area.is_finite()) {
            continue;
        }
        let mut rgb = [0.0f32; 3];
        for (k, v) in rgb.iter_mut().enumerate() {
            let tint =
                colour.get(k).copied().unwrap_or(0.0) * part.tint.get(k).copied().unwrap_or(1.0);
            *v = part.mean.get(k).copied().unwrap_or(0.0) * tint.clamp(0.0, 1.0) * alpha * area;
        }
        let w = luminance(rgb);
        for (o, v) in out.rgb.iter_mut().zip(rgb) {
            *o += v;
        }
        for (o, v) in out.centre.iter_mut().zip(centre) {
            *o += v * w;
        }
        *weight += w;
        out.area += area;
        any |= w > 0.0;
    }
    any
}

impl EffectArt {
    /// The emission of `draws` (game space).
    pub fn emission(&self, draws: &[Draw<'_>]) -> Emission {
        let mut out = Emission::default();
        let mut weight = 0.0f32;
        let mut bounds = Bounds {
            lo: [f32::MAX; 3],
            hi: [f32::MIN; 3],
        };
        for draw in draws {
            // Our own flame is a look, not a source: the light comes from the effect's data.
            if is_our_flame(draw) {
                continue;
            }
            match draw {
                Draw::Billboard {
                    centre,
                    width,
                    height,
                    colour,
                    mesh,
                    ..
                } => {
                    let Some(m) = self.meshes.get(*mesh) else {
                        continue;
                    };
                    let scale = (width * height).abs();
                    if add(&mut out, &mut weight, m, *colour, *centre, |p| {
                        p.areas[0] * scale
                    }) {
                        let w = width.abs();
                        bounds.take(*centre, [w, w, height.abs()]);
                    }
                }
                Draw::Mesh {
                    frame,
                    colour,
                    mesh,
                } => {
                    let Some(m) = self.meshes.get(*mesh) else {
                        continue;
                    };
                    let [x, y, z] = [0, 1, 2].map(|k| frame.axis_length(k));
                    let scale = (x * y + y * z + z * x) / 3.0;
                    let centre = frame.point(m.middle);
                    if add(&mut out, &mut weight, m, *colour, centre, |p| {
                        p.areas[1] * scale
                    }) {
                        let r = m.radius * x.max(y);
                        bounds.take(centre, [r, r, m.radius * z]);
                    }
                }
                Draw::Decal {
                    frame,
                    colour,
                    mesh,
                } => {
                    let Some(m) = self.meshes.get(*mesh) else {
                        continue;
                    };
                    let scale = frame.axis_length(0) * frame.axis_length(1);
                    add(&mut out, &mut weight, m, *colour, frame.pos, |p| {
                        p.areas[2] * scale
                    });
                }
            }
        }
        if weight > 0.0 {
            out.centre = out.centre.map(|v| v / weight);
        }
        out.stretch = bounds.stretch();
        out
    }
}

/// Whether `draw` is a frame of our flame.
fn is_our_flame(draw: &Draw<'_>) -> bool {
    matches!(draw, Draw::Billboard { mesh, .. } if FLAME_MESHES.contains(mesh))
}

/// The share of an effect's own adding quads that stays under our flame (sparks and the glow
/// round it survive).
pub const ORIGINAL_SHARE: f32 = 0.6;

/// One flame of an effect (a gate's torches are one effect with several).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flame {
    /// Its foot, relative to the effect's root (game space, z up).
    pub foot: [f32; 3],
    pub half_height: f32,
}

/// Where an effect object's glow and flames stand, relative to its root, measured over a few
/// seconds of its own movie.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    /// The middle of what it adds.
    pub centre: [f32; 3],
    /// The bodies its adding quads gather in, at most [`MAX_FLAMES`].
    pub flames: Vec<Flame>,
}

/// The most flames one effect has.
pub const MAX_FLAMES: usize = 8;

/// [`Profile`] of `object`; empty for an effect that adds nothing.
pub fn profile(lib: &EffectLibrary, art: &EffectArt, object: ObjectId) -> Profile {
    let inst = EffectInstance {
        object,
        key: 1,
        begin: 0.0,
        end: 0.0,
        power: 1.0,
        alpha: 1.0,
        kind: 0,
        line: 0,
        target: Placement::Point(Frame::at([0.0; 3])),
        source: None,
    };
    let floor = |_: f32, _: f32| 0.0;
    let mut out = Profile::default();
    let mut weight = 0.0f32;
    // The adding quads: centre, half size, weight.
    let mut quads: Vec<([f32; 3], f32, f32)> = Vec::new();
    for step in 0..24 {
        let mut emitted = Emitted::default();
        evaluate(lib, &inst, 2.0 + step as f32 * 0.17, &floor, &mut emitted);
        let emission = art.emission(&emitted.draws);
        let power = emission.power();
        for (o, v) in out.centre.iter_mut().zip(emission.centre) {
            *o += v * power;
        }
        weight += power;
        for draw in &emitted.draws {
            let Draw::Billboard {
                centre,
                width,
                height,
                colour,
                mesh,
                ..
            } = draw
            else {
                continue;
            };
            // Weighted by the cube of the size: the sparks and embers do not count.
            let w = colour[3].max(0.0) * (width * height).abs().powf(1.5);
            if w > 0.0 && colour[3] > 0.15 && art.adds(mesh) {
                quads.push((*centre, (width.abs() + height.abs()) * 0.5, w));
            }
        }
    }
    if weight > 0.0 {
        out.centre = out.centre.map(|v| v / weight);
    }
    out.flames = gather(&quads);
    out
}

/// The bodies the quads gather in over the ground plane.
fn gather(quads: &[([f32; 3], f32, f32)]) -> Vec<Flame> {
    let total: f32 = quads.iter().map(|q| q.2).sum();
    if total <= 0.0 {
        return Vec::new();
    }
    let usual = quads.iter().map(|q| q.1 * q.2).sum::<f32>() / total;
    let radius = (usual * 1.3).max(1.2);
    // (weighted sum of the centres, of the half sizes, weight, highest top)
    let mut bodies: Vec<([f32; 3], f32, f32, f32)> = Vec::new();
    for &(centre, half, w) in quads {
        let top = centre[2] + half * 0.5;
        let near = bodies.iter_mut().find(|b| {
            let [x, y, _] = b.0.map(|v| v / b.2);
            let (dx, dy) = (x - centre[0], y - centre[1]);
            (dx * dx + dy * dy).sqrt() <= radius
        });
        if let Some(b) = near {
            for (s, v) in b.0.iter_mut().zip(centre) {
                *s += v * w;
            }
            b.1 += half * w;
            b.2 += w;
            b.3 = b.3.max(top);
        } else if bodies.len() < MAX_FLAMES {
            bodies.push((centre.map(|v| v * w), half * w, w, top));
        }
    }
    bodies
        .into_iter()
        .map(|(sum, half, w, top)| {
            let middle = sum.map(|v| v / w);
            let half = half / w;
            let foot = middle[2] - half;
            let top = top.min(middle[2] + 2.8 * half);
            Flame {
                foot: [middle[0], middle[1], foot],
                half_height: ((top - foot) * 0.5).max(half),
            }
        })
        .collect()
}
impl EffectArt {
    /// Whether `mesh` has an adding part.
    pub fn adds(&self, mesh: &str) -> bool {
        self.meshes.get(mesh).is_some_and(|m| {
            m.parts
                .iter()
                .any(|p| matches!(p.blend, Blend::Additive | Blend::AddOne))
        })
    }
}

/// Our flame's draws over an effect whose profile is `profile`, standing in `root`: for each
/// flame two neighbouring frames of the flipbook cross-faded, tall as the flicker says.
/// `power` is the instance's own (a burning building's damage), `alpha` its fade.
pub fn flame_draws(
    profile: &Profile,
    root: &Frame,
    seed: u32,
    time: f32,
    power: f32,
    alpha: f32,
) -> Vec<Draw<'static>> {
    let size = 0.5 + 0.5 * power.clamp(0.0, 1.0);
    let f = flicker(seed, time);
    let mut out = Vec::new();
    for (n, flame) in profile.flames.iter().enumerate() {
        let half_height = flame.half_height * 1.4 * size * (1.0 + 0.8 * (f - 1.0));
        let half_width = flame.half_height * size * 1.15;
        // The foot stays where the effect's own flame has it.
        let mut at = root.point(flame.foot);
        at[2] += half_height * 0.9;
        let at_frame = (time * FLAME_RATE + ((seed % 97) as usize + n * 5) as f32).max(0.0);
        let first = at_frame.floor() as usize;
        let share = at_frame.fract();
        for (frame, weight) in [(first, 1.0 - share), (first + 1, share)] {
            let Some(mesh) = FLAME_MESHES.get(frame % FLAME_FRAMES) else {
                continue;
            };
            out.push(Draw::Billboard {
                centre: at,
                width: half_width,
                height: half_height,
                colour: [1.0, 1.0, 1.0, (weight * alpha).clamp(0.0, 1.0)],
                mesh,
                // No heading: the flame stands upright whatever the camera's turn.
                heading: f32::NAN,
            });
        }
    }
    out
}

/// The lights of a fire that has none in the data: what it adds, shared among its flames, each
/// light at the middle of its flame.
pub fn flame_lights(emission: &Emission, profile: &Profile, root: &Frame) -> Vec<LightDraw> {
    let count = profile.flames.len().max(1) as f32;
    let share = Emission {
        rgb: emission.rgb.map(|v| v / count),
        ..*emission
    };
    profile
        .flames
        .iter()
        .filter_map(|flame| {
            let mut at = root.point(flame.foot);
            at[2] += flame.half_height;
            share.light(at)
        })
        .collect()
}
/// The mean screen colour of the texels a part's uv box covers: `rgb x alpha` for a
/// `SRCALPHA, ONE` part, `rgb` alone for `ONE_ONE` and the premultiplied mode.
pub(super) fn mean_texel(layer: &[u8], side: u32, uvs: &[[f32; 2]], blend: Blend) -> [f32; 3] {
    if !matches!(
        blend,
        Blend::Additive | Blend::AddOne | Blend::Premultiplied
    ) || side == 0
    {
        return [0.0; 3];
    }
    let span = |k: usize| {
        let values = uvs.iter().filter_map(|u| u.get(k)).copied();
        let lo = values.clone().fold(f32::MAX, f32::min);
        let hi = values.fold(f32::MIN, f32::max);
        // A tiled or empty box: the whole texture.
        if !(lo >= -0.01 && hi <= 1.01 && hi > lo) {
            (0, side)
        } else {
            let a = ((lo.max(0.0) * side as f32).floor() as u32).min(side - 1);
            let b = ((hi.min(1.0) * side as f32).ceil() as u32).clamp(a + 1, side);
            (a, b)
        }
    };
    let ((x0, x1), (y0, y1)) = (span(0), span(1));
    let mut sum = [0.0f64; 3];
    let mut n = 0.0f64;
    for y in y0..y1 {
        for x in x0..x1 {
            let at = ((y * side + x) * 4) as usize;
            let Some(&[r, g, b, a]) = layer.get(at..at + 4) else {
                continue;
            };
            let a = if blend == Blend::Additive {
                f64::from(a) / 255.0
            } else {
                1.0
            };
            for (s, c) in sum.iter_mut().zip([r, g, b]) {
                *s += f64::from(c) / 255.0 * a;
            }
            n += 1.0;
        }
    }
    if n == 0.0 {
        return [0.0; 3];
    }
    sum.map(|v| (v / n) as f32)
}

/// The flames' flicker at `time` seconds for the instance `seed`: the same number drives our
/// flame's height and the fire light's brightness, so they move together
/// (RENDER-01-R36-xlight36-3). About 0.8..1.2, mean 1.
pub fn flicker(seed: u32, time: f32) -> f32 {
    let s = (seed % 628) as f32 * 0.01;
    1.0 + 0.09 * (time * 7.3 + s).sin()
        + 0.06 * (time * 13.1 + s * 2.7).sin()
        + 0.045 * (time * 23.9 + s * 5.3).sin()
}

/// Frames of our flame flipbook, and how fast it plays.
pub const FLAME_FRAMES: usize = 16;
/// See [`FLAME_FRAMES`].
pub const FLAME_RATE: f32 = 13.0;
/// The flipbook's mesh names (`EffectArt` makes them beside the install's).
pub const FLAME_MESHES: [&str; FLAME_FRAMES] = [
    "xlight_flame_00",
    "xlight_flame_01",
    "xlight_flame_02",
    "xlight_flame_03",
    "xlight_flame_04",
    "xlight_flame_05",
    "xlight_flame_06",
    "xlight_flame_07",
    "xlight_flame_08",
    "xlight_flame_09",
    "xlight_flame_10",
    "xlight_flame_11",
    "xlight_flame_12",
    "xlight_flame_13",
    "xlight_flame_14",
    "xlight_flame_15",
];

/// Value noise over `x` and `y`, repeating every `period` along `y`.
fn noise(x: f32, y: f32, period: i32) -> f32 {
    let hash = |i: i32, j: i32| {
        let mut h = (i as u32).wrapping_mul(0x9E37_79B1)
            ^ (j.rem_euclid(period) as u32).wrapping_mul(0x85EB_CA6B);
        h ^= h >> 13;
        h = h.wrapping_mul(0xC2B2_AE35);
        (h >> 16) as f32 / 65535.0
    };
    let (i, j) = (x.floor(), y.floor());
    let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v) = (smooth(x - i), smooth(y - j));
    let (i, j) = (i as i32, j as i32);
    let low = hash(i, j) + (hash(i + 1, j) - hash(i, j)) * u;
    let high = hash(i, j + 1) + (hash(i + 1, j + 1) - hash(i, j + 1)) * u;
    low + (high - low) * v
}

/// Frame `frame` of our flame, `side` texels square, RGBA (ours, made here: no art of anyone's).
/// Tongues of noise rising through a tapering body, white-yellow in the core to deep red at the
/// edge; the loop closes after [`FLAME_FRAMES`].
pub fn flame_texels(frame: usize, side: u32) -> Vec<u8> {
    let phase = (frame % FLAME_FRAMES) as f32 / FLAME_FRAMES as f32;
    let mut out = Vec::with_capacity((side * side * 4) as usize);
    let smooth = |a: f32, b: f32, v: f32| {
        let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    for row in 0..side {
        // 0 at the foot, 1 at the tip.
        let y = 1.0 - (row as f32 + 0.5) / side as f32;
        for column in 0..side {
            let x = (column as f32 + 0.5) / side as f32 * 2.0 - 1.0;
            // Two octaves scrolling upwards, each a whole number of its periods per loop.
            let a = noise(x * 3.0 + 7.0, y * 4.0 - phase * 4.0, 4);
            let b = noise(x * 6.0 + 3.0, y * 8.0 - phase * 16.0, 8);
            let c = noise(x * 2.0 + 11.0, y * 3.0 - phase * 6.0, 6);
            let sway = (c - 0.5) * 0.9 * y + (b - 0.5) * 0.35 * y;
            let width = 0.62 * (1.0 - y).max(0.0).powf(0.55) * smooth(-0.1, 0.22, y);
            let d = (x + sway).abs() / width.max(1e-3);
            let tongues = 0.45 + 0.9 * a + 0.35 * b;
            let body = (1.0 - smooth(0.15, 1.05, d)) * smooth(0.0, 0.1, y);
            let heat = (body * tongues * (1.15 - y * y)).clamp(0.0, 1.0);
            let red = smooth(0.02, 0.3, heat);
            let green = 0.12 * red + 0.55 * smooth(0.25, 0.7, heat) + 0.28 * smooth(0.7, 1.0, heat);
            let blue = 0.05 * smooth(0.2, 0.6, heat) + 0.55 * smooth(0.75, 1.0, heat);
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            out.extend_from_slice(&[byte(red), byte(green), byte(blue), byte(heat)]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn a_derived_light_keeps_the_hue_and_grows_with_the_emission() {
        let blue = Emission {
            rgb: [0.2, 0.4, 2.0],
            centre: [0.0; 3],
            area: 1.0,
            stretch: 1.0,
        };
        let one = blue.light([1.0, 2.0, 3.0]).unwrap();
        assert!((one.colour[0] / one.colour[2] - 0.1).abs() < 1e-4);
        let four = Emission {
            rgb: blue.rgb.map(|v| v * 4.0),
            ..blue
        };
        let four = four.light([0.0; 3]).unwrap();
        assert!(four.range > one.range && four.colour[2] > one.colour[2]);
        assert!(luminance([four.colour[0], four.colour[1], four.colour[2]]) <= LUMA_CAP + 1e-4);
        // A great white glow is held at the campfire's luminance and one and a half lanterns.
        let white = Emission {
            rgb: [50.0; 3],
            ..blue
        };
        let white = white.light([0.0; 3]).unwrap();
        assert!((white.colour[0] - LUMA_CAP).abs() < 1e-3, "{white:?}");
        assert_eq!(white.range, REACH_MAX);
        assert!(Emission::default().light([0.0; 3]).is_none());
    }

    #[test]
    fn the_flame_is_bright_low_in_the_middle_dark_at_the_rim_and_loops() {
        let side = 64u32;
        let frame = flame_texels(0, side);
        let at = |x: u32, y: u32| frame[((y * side + x) * 4 + 3) as usize];
        assert!(at(32, 48) > 150, "{}", at(32, 48));
        assert!(at(0, 48) == 0 && at(32, 0) < 30);
        assert_eq!(frame, flame_texels(FLAME_FRAMES, side));
        assert_ne!(frame, flame_texels(1, side));
        for k in 0..400 {
            let f = flicker(5, k as f32 * 0.037);
            assert!((0.78..=1.22).contains(&f), "{f}");
        }
    }

    #[test]
    fn the_mean_texel_takes_the_alpha_only_for_the_srcalpha_add() {
        let pre = mean_texel(
            &[255, 0, 0, 0],
            1,
            &[[0.0, 0.0], [1.0, 1.0]],
            Blend::Premultiplied,
        );
        assert!((pre[0] - 1.0).abs() < 1e-3, "{pre:?}");
        let texels = [255, 128, 0, 0, 255, 128, 0, 255];
        let mut square = texels.to_vec();
        square.extend_from_slice(&texels);
        let uv = [[0.0, 0.0], [1.0, 1.0]];
        let add = mean_texel(&square, 2, &uv, Blend::Additive);
        assert!((add[0] - 0.5).abs() < 1e-3, "{add:?}");
        let one = mean_texel(&square, 2, &uv, Blend::AddOne);
        assert!((one[0] - 1.0).abs() < 1e-3, "{one:?}");
        assert_eq!(mean_texel(&square, 2, &uv, Blend::Alpha), [0.0; 3]);
    }

    /// The lighting lab's effect-light rows scale the gain and the clamp (1 = the constants).
    #[test]
    fn the_lab_gain_and_clamp_scale_a_derived_light() {
        let glow = Emission {
            rgb: [2.0, 1.2, 0.5],
            centre: [0.0; 3],
            area: 1.0,
            stretch: 1.0,
        };
        let base = glow.light_scaled([0.0; 3], 1.0, 1.0).unwrap();
        assert_eq!(
            Some(base),
            glow.light([0.0; 3]),
            "the defaults are the constants"
        );
        let dim = glow.light_scaled([0.0; 3], 0.5, 1.0).unwrap();
        let strong = glow.light_scaled([0.0; 3], 4.0, 1.0).unwrap();
        assert!(dim.colour[0] < base.colour[0] && strong.colour[0] > base.colour[0]);
        let capped = glow.light_scaled([0.0; 3], 4.0, 0.3).unwrap();
        assert!(
            capped.colour[0] < strong.colour[0],
            "a lower clamp holds the light back"
        );
        assert!(
            luminance([capped.colour[0], capped.colour[1], capped.colour[2]])
                <= LUMA_CAP * 0.3 + 1e-4
        );
    }
}
