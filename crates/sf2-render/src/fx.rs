// SPDX-License-Identifier: GPL-3.0-or-later
//! SpellForce 2's effects on OpenForce's effect drawing, first step (`SF2-RENDER-FX`): an effect
//! instance on a deterministic clock, a CPU particle emitter, billboards and lights, handed to
//! `sf-render`'s effect pass as an [`EffectBatch`] and the effect textures as an [`EffectArt`].
//!
//! What is SpellForce 2's, with sources in `SF2-EFFECTS`: the track clock and its hold read
//! (`SF2-FX-CURVE`), the angle order (`SF2-FX-ROTATE-ORDER`), the ids an element reads
//! (`SF2-FX-ELEMENT-TRACKS`), the texture cells (`SF2-FX-TEXTURE-CELL`), the billboard quad
//! (`SF2-FX-BILLBOARD-QUAD`), the light's single radius (`SF2-FX-LIGHT-INPUTS`) and the blend
//! enums (`SF2-FX-BLEND-ENUM`).
//!
//! What is **ours** until the engine's per-frame update is read (`SF2-RENDER-FX-STANDIN`): the
//! spawn cadence, the emission box and direction rule, the colour/size/alpha blend over a life,
//! the billboard size, the light colour, and the blend modes `sf-render` has no equivalent for.
//!
//! Meshes, decals, satellites and animated meshes are counted, not drawn. This module reads no
//! file: the caller hands it a [`FileSource`]. The SF2 frame is the renderer's
//! (`SF2-RENDER-BASIS`), so positions need no conversion.

use std::collections::{BTreeMap, BTreeSet};

use sf2_effects::{
    candidate_paths, hold, parameter, Clock, Dim, Effect, Element, ElementKind, Link, RefKind,
    Reference, Track,
};
use sf_render::effects::draw::{FxVertex, TIER_SIDES};
use sf_render::effects::stamped_alpha;
use sf_render::math::DISPLAY_GAMMA;
use sf_render::scene::Blend;
use sf_render::{Camera, Vec3};

pub use sf_render::effects::{EffectArt, EffectBatch, EffectLight, MAX_EFFECT_LIGHTS};

use crate::layers::FileSource;

/// The most particles one emitter draws.
pub const MAX_PARTICLES_PER_EMITTER: u32 = 4096;
/// The most quads one frame holds.
pub const MAX_QUADS: usize = 1 << 16;
/// The length of an effect (or element) that states none, seconds. Ours.
pub const DEFAULT_LENGTH: f32 = 1.0;

/// The attribute `BlendMode` stores (`SF2-FX-BLEND-ENUM`).
mod blend_code {
    pub const DISABLE: u32 = 0x302;
    pub const ADD: u32 = 0x303;
    pub const ADD_SOFT: u32 = 0x305;
    pub const SUBTRACT: u32 = 0x306;
    pub const MULTIPLY: u32 = 0x308;
    pub const BLEND: u32 = 0x30B;
    pub const MIN: u32 = 0x30E;
    pub const MAX: u32 = 0x30F;
}

/// A blend mode as the data names it (`SF2-FX-BLEND-ENUM`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FxBlend {
    /// `disable`: solid.
    Disable,
    /// `add`.
    Add,
    /// `add soft`.
    AddSoft,
    /// `blend`.
    Blend,
    /// `max`.
    Max,
    /// `min`.
    Min,
    /// `multiply`.
    Multiply,
    /// `subtract`.
    Subtract,
    /// A stored number no label of the loader pairs with.
    Unknown(u32),
}

impl FxBlend {
    /// A `Particle BlendMode` value (`src: 0x00930170 [decomp]`).
    #[must_use]
    pub const fn particle(code: u32) -> Self {
        match code {
            1 => Self::Add,
            2 => Self::AddSoft,
            3 => Self::Subtract,
            4 => Self::Multiply,
            5 => Self::Blend,
            6 => Self::Min,
            7 => Self::Max,
            other => Self::Unknown(other),
        }
    }

    /// A `BlendMode` value of a billboard or decal (`src: 0x00930170 [decomp]`).
    #[must_use]
    pub const fn element(code: u32) -> Self {
        match code {
            blend_code::DISABLE => Self::Disable,
            blend_code::ADD => Self::Add,
            blend_code::ADD_SOFT => Self::AddSoft,
            blend_code::SUBTRACT => Self::Subtract,
            blend_code::MULTIPLY => Self::Multiply,
            blend_code::BLEND => Self::Blend,
            blend_code::MIN => Self::Min,
            blend_code::MAX => Self::Max,
            other => Self::Unknown(other),
        }
    }

    /// The `sf-render` blend this mode is drawn with. `add soft` and `max` draw as additive,
    /// `multiply`, `subtract` and `min` (which darken) and unknown numbers as the alpha blend:
    /// ours, the effect pass has no equivalent (`SF2-RENDER-FX-STANDIN`).
    #[must_use]
    pub const fn drawn_as(self) -> Blend {
        match self {
            Self::Disable => Blend::Opaque,
            Self::Add | Self::AddSoft | Self::Max => Blend::Additive,
            _ => Blend::Alpha,
        }
    }

    /// Whether [`FxBlend::drawn_as`] is a stand-in for the data's mode.
    #[must_use]
    pub const fn approximated(self) -> bool {
        !matches!(self, Self::Disable | Self::Add | Self::Blend)
    }
}

/// Where an effect is: its own frame's origin and the figures it links to (`SF2-FX-LINK`). Slot
/// positions are the caller's (a figure's bone, `SF2-FX-ANCHOR`); without one the element sits at
/// the figure's position.
#[derive(Debug, Clone, Default)]
pub struct Placement {
    /// The effect's own frame (`parent=""`).
    pub origin: [f32; 3],
    /// `parent="Source"`.
    pub source: [f32; 3],
    /// `parent="Destination"`.
    pub destination: [f32; 3],
    /// Positions of named slots or bones of the source figure.
    pub source_slots: BTreeMap<String, [f32; 3]>,
    /// Positions of named slots or bones of the destination figure.
    pub destination_slots: BTreeMap<String, [f32; 3]>,
}

impl Placement {
    /// Everything at one point.
    #[must_use]
    pub fn at(point: [f32; 3]) -> Self {
        Self {
            origin: point,
            source: point,
            destination: point,
            ..Self::default()
        }
    }

    /// The position of a link; `false` in the second value when a named slot had none.
    fn resolve(&self, link: Option<&Link>) -> ([f32; 3], bool) {
        let Some(link) = link else {
            return (self.origin, true);
        };
        let (base, slots) = match link.parent.as_str() {
            "Source" => (self.source, Some(&self.source_slots)),
            "Destination" => (self.destination, Some(&self.destination_slots)),
            _ => (self.origin, None),
        };
        if link.slot.is_empty() {
            return (base, true);
        }
        match slots.and_then(|s| s.get(&link.slot)) {
            Some(found) => (*found, true),
            None => (base, false),
        }
    }
}

/// A running effect: the file, its seed and where it is.
#[derive(Debug, Clone)]
pub struct EffectInstance<'a> {
    /// The parsed file.
    pub effect: &'a Effect,
    /// Separates the random streams of instances.
    pub seed: u64,
    /// Where it is.
    pub placement: Placement,
    /// `dim="Power"`, `0..=1`.
    pub power: f32,
    /// Whether particles are born again after dying, as a persistent effect's do (ours).
    pub looping: bool,
}

impl<'a> EffectInstance<'a> {
    /// A one-shot instance at `placement`.
    #[must_use]
    pub fn new(effect: &'a Effect, seed: u64, placement: Placement) -> Self {
        Self {
            effect,
            seed,
            placement,
            power: 1.0,
            looping: false,
        }
    }

    /// The effect's length in seconds.
    #[must_use]
    pub fn length(&self) -> f32 {
        positive(self.effect.length()).unwrap_or(DEFAULT_LENGTH)
    }

    /// The effect at `time` seconds after it began. Pure: the same instance and time always give
    /// the same frame.
    #[must_use]
    pub fn evaluate(&self, time: f32) -> FxFrame {
        let time = if time.is_finite() { time.max(0.0) } else { 0.0 };
        let length = self.length();
        let mut walk = Walk {
            instance: self,
            time,
            length,
            frame: FxFrame::default(),
            index: 0,
        };
        let root = Transform::of(&self.effect.tracks, walk.clock(length, 0.0, None));
        for element in &self.effect.elements {
            walk.element(element, root, length);
        }
        walk.frame
    }

    /// The frame at `progress` (`0..=1` of the effect's length).
    #[must_use]
    pub fn at_progress(&self, progress: f32) -> FxFrame {
        self.evaluate(progress.clamp(0.0, 1.0) * self.length())
    }
}

/// One camera-facing quad.
#[derive(Debug, Clone, PartialEq)]
pub struct Quad {
    /// Its centre, SF2 (renderer) space.
    pub centre: [f32; 3],
    /// Half width and half height (the corners sit at `centre +- w R +- h U`).
    pub half: [f32; 2],
    /// The roll in the view plane, radians.
    pub roll: f32,
    /// Encoded rgb and alpha.
    pub colour: [f32; 4],
    /// The data's blend mode.
    pub blend: FxBlend,
    /// The texture as the element names it.
    pub texture: String,
    /// `[u0, v0, u1, v1]`.
    pub uv: [f32; 4],
    /// Keep the world's up axis (`AlignY`, an inference, `SF2-FX-BILLBOARD-QUAD`).
    pub stand_up: bool,
}

/// One light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    /// Its centre.
    pub position: [f32; 3],
    /// `Light Range`: its radius in world units.
    pub range: f32,
    /// Encoded rgb.
    pub colour: [f32; 3],
}

/// What a frame holds, and what it left out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Emitters evaluated.
    pub emitters: usize,
    /// Particles alive.
    pub particles: usize,
    /// Billboards drawn.
    pub billboards: usize,
    /// Lights emitted.
    pub lights: usize,
    /// Mesh elements, not drawn yet.
    pub meshes: usize,
    /// Decal elements, not drawn yet.
    pub decals: usize,
    /// Satellite elements, not drawn yet.
    pub satellites: usize,
    /// Animated meshes, not drawn yet.
    pub animated_meshes: usize,
    /// Elements of an unknown kind.
    pub unknown: usize,
    /// Links naming a slot the placement had no position for.
    pub unresolved_slots: usize,
    /// Quads whose blend mode is approximated.
    pub approximated_blend: usize,
    /// Quads or particles refused for the frame's limits.
    pub dropped: usize,
}

/// An effect at one moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FxFrame {
    /// The quads: particles and billboards.
    pub quads: Vec<Quad>,
    /// The lights.
    pub lights: Vec<Light>,
    /// What was counted.
    pub counts: Counts,
}

impl FxFrame {
    /// Append another instance's frame.
    pub fn merge(&mut self, other: FxFrame) {
        let room = MAX_QUADS.saturating_sub(self.quads.len());
        let dropped = other.quads.len().saturating_sub(room);
        self.quads.extend(other.quads.into_iter().take(room));
        self.lights.extend(other.lights);
        let (a, b) = (&mut self.counts, other.counts);
        a.emitters += b.emitters;
        a.particles += b.particles;
        a.billboards += b.billboards;
        a.lights += b.lights;
        a.meshes += b.meshes;
        a.decals += b.decals;
        a.satellites += b.satellites;
        a.animated_meshes += b.animated_meshes;
        a.unknown += b.unknown;
        a.unresolved_slots += b.unresolved_slots;
        a.approximated_blend += b.approximated_blend;
        a.dropped += b.dropped + dropped;
    }
}

fn positive(value: Option<f32>) -> Option<f32> {
    value.filter(|v| v.is_finite() && *v > f32::EPSILON)
}

/// A stable hash of the stream of one random number.
fn random(seed: u64, element: u32, particle: u32, channel: u32) -> f32 {
    let mut x = seed
        .wrapping_add(u64::from(element).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(u64::from(particle).wrapping_mul(0xBF58_476D_1CE4_E5B9))
        .wrapping_add(u64::from(channel).wrapping_mul(0x94D0_49BB_1331_11EB));
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 40) as f32 / (1u64 << 24) as f32
}

/// The clocks a track list is read at.
#[derive(Debug, Clone, Copy)]
struct Reading {
    clock: Clock,
    seed: u64,
    element: u32,
}

impl Reading {
    fn value(self, track: &Track) -> Option<[f32; 3]> {
        let mut clock = self.clock;
        if track.dim == Dim::Random {
            // A value hashed from the clock, new every track length (ours).
            let step = positive(track.length).unwrap_or(DEFAULT_LENGTH);
            let tick = (clock.effect_time / step).floor().max(0.0) as u32;
            clock.random = Some(random(self.seed, self.element, tick, 100));
        }
        if track.dim == Dim::Size && clock.size.is_none() {
            clock.size = Some(0.0);
        }
        let at = parameter(&track.dim, clock)?;
        hold(track, at).map(sf2_effects::Sampled::as_vec3)
    }

    fn vector(self, tracks: &[Track], name: &str, default: [f32; 3]) -> [f32; 3] {
        find(tracks, name)
            .and_then(|t| self.value(t))
            .filter(|v| v.iter().all(|c| c.is_finite()))
            .unwrap_or(default)
    }

    fn scalar(self, tracks: &[Track], name: &str, default: f32) -> f32 {
        self.vector(tracks, name, [default; 3])[0]
    }
}

fn find<'a>(tracks: &'a [Track], name: &str) -> Option<&'a Track> {
    tracks
        .iter()
        .find(|t| t.kind_name == name && !t.entries.is_empty())
}

/// A frame of reference: a basis of three row vectors and an offset (`SF2-FX-ROTATE-ORDER`).
#[derive(Debug, Clone, Copy)]
struct Transform {
    rows: [[f32; 3]; 3],
    offset: [f32; 3],
}

impl Transform {
    const IDENTITY: Self = Self {
        rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        offset: [0.0; 3],
    };

    /// The `Translate`, `Scale` and `Rotate` tracks of a list.
    fn of(tracks: &[Track], reading: Reading) -> Self {
        let offset = reading.vector(tracks, "Translate", [0.0; 3]);
        let scale = reading.vector(tracks, "Scale", [1.0; 3]);
        let angles = reading.vector(tracks, "Rotate", [0.0; 3]);
        let mut rows = Self::IDENTITY.rows;
        for (row, factor) in rows.iter_mut().zip(scale) {
            *row = row.map(|c| c * factor);
        }
        for row in &mut rows {
            *row = rotate(*row, angles);
        }
        Self { rows, offset }
    }

    /// A direction carried by the basis.
    fn vector(&self, p: [f32; 3]) -> [f32; 3] {
        let [x, y, z] = p;
        let [a, b, c] = self.rows;
        add(add(a.map(|v| v * x), b.map(|v| v * y)), c.map(|v| v * z))
    }

    fn point(&self, p: [f32; 3]) -> [f32; 3] {
        add(self.vector(p), self.offset)
    }

    /// `child` seen through `self`.
    fn then(&self, child: &Transform) -> Transform {
        Transform {
            rows: child.rows.map(|row| self.vector(row)),
            offset: self.point(child.offset),
        }
    }

    fn row_length(&self, row: usize) -> f32 {
        self.rows.get(row).map_or(0.0, |r| norm(*r))
    }
}

/// The three angles applied y (x-z plane), then z (x-y), then x (y-z) to one basis row
/// (`src: 0x009001A0`, `0x00631250`, `0x00784DC0`, `0x0076C900` \[decomp\]).
#[must_use]
pub fn rotate(row: [f32; 3], angles: [f32; 3]) -> [f32; 3] {
    let [mut x, mut y, mut z] = row;
    let (s, c) = angles[1].sin_cos();
    (x, z) = (c * x - s * z, c * z + s * x);
    let (s, c) = angles[2].sin_cos();
    (y, x) = (c * y - s * x, c * x + s * y);
    let (s, c) = angles[0].sin_cos();
    (z, y) = (c * z - s * y, c * y + s * z);
    [x, y, z]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn norm([x, y, z]: [f32; 3]) -> f32 {
    (x * x + y * y + z * z).sqrt()
}

fn combine(a: [f32; 3], b: [f32; 3], f: impl Fn(f32, f32) -> f32) -> [f32; 3] {
    let ([ax, ay, az], [bx, by, bz]) = (a, b);
    [f(ax, bx), f(ay, by), f(az, bz)]
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    combine(a, b, |a, b| a + (b - a) * t)
}

/// The cells per side a `... Division` value selects (`SF2-FX-TEXTURE-CELL`).
fn cells(value: f32) -> u32 {
    1u32 << (value.round().clamp(0.0, 4.0) as u32)
}

/// The UV rectangle of cell `value` of an `nu x nv` sheet: the value cut to an integer, column
/// `value mod nu`, row `value / nu` (`SF2-FX-TEXTURE-CELL`).
fn cell_uv(value: f32, nu: u32, nv: u32) -> [f32; 4] {
    let index = value.clamp(0.0, f32::from(u16::MAX)) as u32;
    let (u, v) = (index % nu, index / nu);
    let (du, dv) = (1.0 / nu as f32, 1.0 / nv as f32);
    [
        u as f32 * du,
        v as f32 * dv,
        (u + 1) as f32 * du,
        (v + 1) as f32 * dv,
    ]
}

struct Walk<'a, 'b> {
    instance: &'b EffectInstance<'a>,
    time: f32,
    length: f32,
    frame: FxFrame,
    index: u32,
}

impl Walk<'_, '_> {
    /// The clocks of an element of `element_length` seconds read at `time`.
    fn clock(&self, element_length: f32, time: f32, size: Option<f32>) -> Reading {
        Reading {
            clock: Clock {
                effect_time: time,
                effect_progress: (time / self.length).clamp(0.0, 1.0),
                element_time: time,
                element_length,
                size,
                power: self.instance.power,
                random: None,
            },
            seed: self.instance.seed,
            element: self.index,
        }
    }

    fn now(&self, element_length: f32) -> Reading {
        self.clock(element_length, self.time, None)
    }

    fn element(&mut self, element: &Element, parent: Transform, inherited: f32) {
        self.index = self.index.wrapping_add(1);
        let length = positive(element.attrs.f32("length")).unwrap_or(inherited);
        match &element.kind {
            ElementKind::Emitter => self.emitter(element, parent, length),
            ElementKind::Billboard => self.billboard(element, parent, length),
            ElementKind::Light => self.light(element, parent, length),
            ElementKind::Effect => {
                let reading = self.now(length);
                let own = parent.then(&Transform::of(&element.tracks, reading));
                for child in &element.elements {
                    self.element(child, own, length);
                }
                return;
            }
            ElementKind::Mesh => self.frame.counts.meshes += 1,
            ElementKind::Decal => self.frame.counts.decals += 1,
            ElementKind::Satellite => self.frame.counts.satellites += 1,
            ElementKind::AnimatedMesh => self.frame.counts.animated_meshes += 1,
            ElementKind::Unknown(_) => self.frame.counts.unknown += 1,
        }
        for child in &element.elements {
            self.element(child, parent, length);
        }
    }

    /// The element's own frame in the world at `reading`, hung where its link says.
    fn placed(&self, element: &Element, parent: Transform, reading: Reading) -> Transform {
        let (base, _) = self.instance.placement.resolve(element.link.as_ref());
        let own = parent.then(&Transform::of(&element.tracks, reading));
        Transform {
            rows: own.rows,
            offset: add(base, own.offset),
        }
    }

    fn count_slot(&mut self, element: &Element) {
        if !self.instance.placement.resolve(element.link.as_ref()).1 {
            self.frame.counts.unresolved_slots += 1;
        }
    }

    fn push(&mut self, quad: Quad) -> bool {
        let finite = quad.centre.iter().all(|c| c.is_finite())
            && quad.half.iter().all(|c| c.is_finite())
            && quad.colour.iter().all(|c| c.is_finite())
            && quad.roll.is_finite();
        if !finite || self.frame.quads.len() >= MAX_QUADS {
            self.frame.counts.dropped += 1;
            return false;
        }
        if quad.blend.approximated() {
            self.frame.counts.approximated_blend += 1;
        }
        self.frame.quads.push(quad);
        true
    }

    /// The particle emitter. The cadence is ours (`SF2-RENDER-FX-STANDIN`): particle `i` is born
    /// at the fraction `frac(Phase Start + Phase Variance * u_i)` of the element's length and
    /// lives one length.
    fn emitter(&mut self, element: &Element, parent: Transform, length: f32) {
        self.frame.counts.emitters += 1;
        self.count_slot(element);
        let tracks = &element.tracks;
        let now = self.now(length);
        let count = now
            .scalar(tracks, "Particles", element.particles().unwrap_or(0) as f32)
            .round()
            .clamp(0.0, MAX_PARTICLES_PER_EMITTER as f32) as u32;
        let Some(texture) = element.resource().filter(|r| !r.is_empty()) else {
            return;
        };
        let world = element.link.as_ref().is_some_and(|l| l.world);
        let phase_start = now.scalar(tracks, "Phase Start", 0.0);
        let phase_variance = now.scalar(tracks, "Phase Variance", 0.0);
        let at_element = self.index;
        for i in 0..count {
            let r = |channel: u32| random(self.instance.seed, at_element, i, channel);
            let signed = |channel: u32| r(channel) * 2.0 - 1.0;
            let born = (phase_start + phase_variance * r(0)).rem_euclid(1.0) * length;
            let mut age = self.time - born;
            if self.instance.looping {
                age = age.rem_euclid(length);
            }
            if !(0.0..length).contains(&age) {
                continue;
            }
            let life = age / length;
            let size_parameter = Some(r(1));
            let birth = self.clock(length, (self.time - age).max(0.0), size_parameter);
            let current = self.clock(length, self.time, size_parameter);
            // What a particle is given at birth.
            let force = birth.scalar(tracks, "Force", 0.0)
                * birth.scalar(tracks, "Speed Factor", 1.0)
                * (1.0 + birth.scalar(tracks, "Random Force Factor", 0.0) * signed(2));
            let geometry = birth.vector(tracks, "Emitter Geometry", [0.0; 3]);
            let direction = birth.vector(tracks, "Force Direction", [0.0; 3]);
            let spread = birth.vector(tracks, "Force Variance", [0.0; 3]);
            let jitter = [signed(3), signed(4), signed(5)];
            let direction = combine(direction, combine(spread, jitter, |s, r| s * r), |d, s| {
                d + s
            });
            let speed = match norm(direction) {
                n if n > f32::EPSILON => force / n,
                _ => 0.0,
            };
            let start = combine(geometry, [r(6), r(7), r(8)], |g, r| g * (r - 0.5));
            // World particles keep the frame of their birth; others follow the element.
            let frame = self.placed(element, parent, if world { birth } else { current });
            let gravity = current.vector(tracks, "Force Gravity", [0.0; 3]);
            let travel = frame.vector(direction.map(|c| c * speed * age));
            let fall = gravity.map(|g| 0.5 * g * age * age);
            let centre = add(add(frame.point(start), travel), fall);
            // What changes over the life.
            let size = {
                let a = current.scalar(tracks, "Start Size ", 0.0);
                let b = current.scalar(tracks, "End Size", a);
                let jitter = 1.0 + current.scalar(tracks, "Random Size", 0.0) * signed(9);
                ((a + (b - a) * life) * jitter).max(0.0)
            };
            let start_colour = current.vector(tracks, "Start Color", [1.0; 3]);
            let end_colour = current.vector(tracks, "End Color", start_colour);
            let rgb = mix(start_colour, end_colour, life);
            let alpha = {
                let a = current.scalar(tracks, "Start Alpha ", 1.0);
                let b = current.scalar(tracks, "End Alpha", a);
                (a + (b - a) * life).clamp(0.0, 1.0)
            };
            let n = cells(current.scalar(tracks, "Particle Texture Division", 0.0));
            // The emitter holds three cells (`Shape`, `Shape2`, `Shape3`); which one a particle
            // shows is not read, so each takes one of those present (ours).
            let slots: Vec<f32> = ["Shape", "Shape2", "Shape3"]
                .iter()
                .filter_map(|name| find(tracks, name).and_then(|t| current.value(t)))
                .map(|v| v[0])
                .collect();
            let pick = (r(10) * slots.len() as f32) as usize;
            let cell = slots.get(pick).copied().unwrap_or(0.0);
            let blend = FxBlend::particle(
                current
                    .scalar(tracks, "Particle BlendMode", 1.0)
                    .round()
                    .max(0.0) as u32,
            );
            let roll = birth.scalar(tracks, "Rotation Offset", 0.0)
                + current.scalar(tracks, "Rotation Speed", 0.0) * age;
            let quad = Quad {
                centre,
                half: [size, size],
                roll,
                colour: [rgb[0], rgb[1], rgb[2], alpha],
                blend,
                texture: texture.to_string(),
                uv: cell_uv(cell, n, n),
                stand_up: false,
            };
            if self.push(quad) {
                self.frame.counts.particles += 1;
            }
        }
    }

    /// A billboard: one textured quad (`SF2-FX-BILLBOARD-QUAD`); its half size is the lengths
    /// of the frame's x and y rows (ours: the field the original reads is not traced).
    fn billboard(&mut self, element: &Element, parent: Transform, length: f32) {
        self.count_slot(element);
        let Some(texture) = element.resource().filter(|r| !r.is_empty()) else {
            return;
        };
        let tracks = &element.tracks;
        let reading = self.now(length);
        let frame = self.placed(element, parent, reading);
        let rgb = reading.vector(tracks, "Color", [1.0; 3]);
        let alpha = reading.scalar(tracks, "Alpha", 1.0).clamp(0.0, 1.0);
        let nu = cells(reading.scalar(tracks, "Texture Division U", 0.0));
        let nv = cells(reading.scalar(tracks, "Texture Division V", 0.0));
        let blend = find(tracks, "BlendMode")
            .and_then(|t| reading.value(t))
            .map_or(FxBlend::Blend, |v| {
                FxBlend::element(v[0].round().max(0.0) as u32)
            });
        let uv = cell_uv(reading.scalar(tracks, "Shape", 0.0), nu, nv);
        let quad = Quad {
            centre: frame.offset,
            half: [frame.row_length(0), frame.row_length(1)],
            roll: 0.0,
            colour: [rgb[0], rgb[1], rgb[2], alpha],
            blend,
            texture: texture.to_string(),
            uv,
            stand_up: find(tracks, "AlignY").is_some()
                && reading.scalar(tracks, "AlignY", 0.0) >= 0.5,
        };
        if self.push(quad) {
            self.frame.counts.billboards += 1;
        }
    }

    /// A light: one radius (`SF2-FX-LIGHT-INPUTS`); its colour is `Color` times `Radiance`,
    /// each channel at most 2 (ours).
    fn light(&mut self, element: &Element, parent: Transform, length: f32) {
        self.count_slot(element);
        let tracks = &element.tracks;
        let reading = self.now(length);
        let frame = self.placed(element, parent, reading);
        let range = reading.scalar(tracks, "Light Range", element.range().unwrap_or(0.0));
        let rgb = reading.vector(tracks, "Color", [1.0; 3]);
        let radiance = reading.scalar(tracks, "Radiance", 1.0).max(0.0);
        let colour = rgb.map(|c| (c * radiance).clamp(0.0, 2.0));
        let finite = frame.offset.iter().all(|c| c.is_finite()) && range.is_finite();
        if !finite || range <= 0.0 || self.frame.lights.len() >= MAX_QUADS {
            return;
        }
        self.frame.lights.push(Light {
            position: frame.offset,
            range,
            colour,
        });
        self.frame.counts.lights += 1;
    }
}

/// The effect textures as `sf-render`'s effect layers.
#[derive(Debug, Clone)]
pub struct FxArt {
    /// The layers the effect pass samples.
    pub art: EffectArt,
    /// The layer reference of each texture name.
    layers: BTreeMap<String, u32>,
    /// Texture names with no readable file: their quads are not drawn, as the engine draws
    /// nothing for them (`SF2-FX-REFS`).
    pub missing: BTreeSet<String>,
}

/// A layer reference is `tier * LAYER_STRIDE + index in the tier`, as `sf-render` encodes it.
const LAYER_STRIDE: u32 = 1024;
const MAX_LAYERS_PER_TIER: usize = 256;

impl Default for FxArt {
    fn default() -> Self {
        let mut art = EffectArt::default();
        // Tier 0 layer 0 is the pass's white fallback.
        let side = TIER_SIDES[0] as usize;
        art.tiers[0].push(vec![255u8; side * side * 4]);
        Self {
            art,
            layers: BTreeMap::new(),
            missing: BTreeSet::new(),
        }
    }
}

impl FxArt {
    /// Load the textures of every quad of `frames` not loaded yet.
    pub fn load<'f>(
        &mut self,
        frames: impl IntoIterator<Item = &'f FxFrame>,
        source: &mut FileSource<'_>,
    ) {
        for frame in frames {
            for quad in &frame.quads {
                self.texture(&quad.texture, source);
            }
        }
    }

    /// Load one texture by the name an element writes.
    pub fn texture(&mut self, name: &str, source: &mut FileSource<'_>) -> Option<u32> {
        if let Some(layer) = self.layers.get(name) {
            return Some(*layer);
        }
        if self.missing.contains(name) {
            return None;
        }
        let layer = self.decode(name, source);
        match layer {
            Some(layer) => {
                self.layers.insert(name.to_string(), layer);
            }
            None => {
                self.missing.insert(name.to_string());
            }
        }
        layer
    }

    fn decode(&mut self, name: &str, source: &mut FileSource<'_>) -> Option<u32> {
        let reference = Reference {
            kind: RefKind::Texture,
            name: name.to_string(),
        };
        let bytes = candidate_paths(&reference).iter().find_map(|p| source(p))?;
        let (width, height, pixels) = match alpha_only(&bytes) {
            Some(found) => found,
            None => {
                let image = sf_image::decode(&bytes).ok()?;
                (image.width, image.height, image.pixels)
            }
        };
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || pixels.len() != w.checked_mul(h)?.checked_mul(4)? {
            return None;
        }
        let edge = width.max(height);
        let tier = TIER_SIDES
            .iter()
            .position(|side| edge <= *side)
            .unwrap_or(TIER_SIDES.len() - 1);
        let held = self.art.tiers.get_mut(tier)?;
        if held.len() >= MAX_LAYERS_PER_TIER {
            return None;
        }
        let side = *TIER_SIDES.get(tier)? as usize;
        let layer = tier as u32 * LAYER_STRIDE + held.len() as u32;
        held.push(resample(&pixels, w, h, side));
        Some(layer)
    }

    /// The layer a texture was given.
    #[must_use]
    pub fn layer(&self, name: &str) -> Option<u32> {
        self.layers.get(name).copied()
    }

    /// How many textures loaded.
    #[must_use]
    pub fn loaded(&self) -> usize {
        self.layers.len()
    }
}

/// The widest and tallest alpha-only sheet read.
const MAX_ALPHA_SIDE: u32 = 4096;

/// An 8-bit alpha-only DDS (pixel flags `DDPF_ALPHA`), the format of the shared particle sheet
/// `std_particles.dds`, which `sf-image` does not decode: mip 0 as white with that alpha (ours:
/// the colour comes from the particle).
fn alpha_only(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    const DDPF_ALPHA: u32 = 0x2;
    let word = |at: usize| {
        let four: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(four))
    };
    if bytes.get(..4)? != b"DDS " || word(80)? != DDPF_ALPHA || word(88)? != 8 {
        return None;
    }
    let (height, width) = (word(12)?, word(16)?);
    if width == 0 || height == 0 || width > MAX_ALPHA_SIDE || height > MAX_ALPHA_SIDE {
        return None;
    }
    let count = width as usize * height as usize;
    let alpha = bytes.get(128..128 + count)?;
    let pixels = alpha.iter().flat_map(|a| [255, 255, 255, *a]).collect();
    Some((width, height, pixels))
}

/// A box-filtered resample of an RGBA8 image to `side` squared.
fn resample(rgba: &[u8], w: usize, h: usize, side: usize) -> Vec<u8> {
    let mut out = vec![0u8; side * side * 4];
    for y in 0..side {
        let y0 = y * h / side;
        let y1 = ((y + 1) * h / side).max(y0 + 1).min(h);
        for x in 0..side {
            let x0 = x * w / side;
            let x1 = ((x + 1) * w / side).max(x0 + 1).min(w);
            let mut sum = [0u32; 4];
            let mut n = 0u32;
            for yy in y0..y1 {
                for xx in x0..x1 {
                    if let Some(px) = rgba.get((yy * w + xx) * 4..(yy * w + xx) * 4 + 4) {
                        for (s, p) in sum.iter_mut().zip(px) {
                            *s += u32::from(*p);
                        }
                        n += 1;
                    }
                }
            }
            let at = (y * side + x) * 4;
            if let (Some(dst), true) = (out.get_mut(at..at + 4), n > 0) {
                for (d, s) in dst.iter_mut().zip(sum) {
                    *d = (s / n) as u8;
                }
            }
        }
    }
    out
}

/// A frame as the effect pass draws it, seen by `camera`: the quads of loaded textures facing the
/// camera (additive first, then alpha back to front) and the lights, nearest the eye first.
/// `ground` is the terrain height under a world `(x, z)`, for the lights' ground pool.
#[must_use]
pub fn batch(
    frame: &FxFrame,
    art: &FxArt,
    camera: &Camera,
    ground: &dyn Fn(f32, f32) -> f32,
) -> EffectBatch {
    let forward = (camera.target - camera.eye).normalize_or(Vec3::new(0.0, 0.0, 1.0));
    let right = camera
        .up
        .cross(forward)
        .normalize_or(Vec3::new(1.0, 0.0, 0.0));
    let up = forward.cross(right).normalize_or(Vec3::Y);
    let flat_right = Vec3::new(right.x, 0.0, right.z).normalize_or(right);
    let mut drawn: Vec<(bool, f32, Blend, [FxVertex; 6])> = Vec::new();
    for quad in &frame.quads {
        let Some(layer) = art.layer(&quad.texture) else {
            continue;
        };
        if quad.colour[3] <= 0.0 || quad.half.iter().all(|h| *h <= 0.0) {
            continue;
        }
        let centre = Vec3::from_array(quad.centre);
        let (r, u) = if quad.stand_up {
            (flat_right, Vec3::Y)
        } else {
            (right, up)
        };
        let (s, c) = quad.roll.sin_cos();
        let across = (r.scale(c) + u.scale(s)).scale(quad.half[0]);
        let along = (u.scale(c) - r.scale(s)).scale(quad.half[1]);
        let blend = quad.blend.drawn_as();
        let adds = sf_render::effects::draw::is_gamma_add(blend);
        let colour = if adds {
            quad.colour
        } else {
            let [cr, cg, cb, ca] = quad.colour;
            let linear = |v: f32| v.max(0.0).powf(DISPLAY_GAMMA);
            [linear(cr), linear(cg), linear(cb), ca]
        };
        let [u0, v0, u1, v1] = quad.uv;
        let corner = |a: f32, b: f32, uv: [f32; 2]| FxVertex {
            position: (centre + across.scale(a) + along.scale(b)).to_array(),
            uv,
            colour,
            layer: layer as f32,
            fog: 0.0,
        };
        let a = corner(-1.0, -1.0, [u0, v1]);
        let b = corner(-1.0, 1.0, [u0, v0]);
        let d = corner(1.0, 1.0, [u1, v0]);
        let e = corner(1.0, -1.0, [u1, v1]);
        let depth = (centre - camera.eye).dot(forward);
        drawn.push((!adds, depth, blend, [a, b, d, a, d, e]));
    }
    // Order-independent adds first, then the rest back to front.
    drawn.sort_by(|x, y| {
        x.0.cmp(&y.0).then_with(|| {
            if x.0 {
                y.1.total_cmp(&x.1)
            } else {
                x.2.mode().cmp(&y.2.mode())
            }
        })
    });
    let mut out = EffectBatch::default();
    for (_, _, blend, vertices) in drawn {
        let first = out.vertices.len() as u32;
        out.vertices.extend_from_slice(&vertices);
        match out.runs.last_mut() {
            Some(run) if run.0 == blend => run.2 += 6,
            _ => out.runs.push((blend, first, 6)),
        }
    }
    let mut lights: Vec<&Light> = frame.lights.iter().collect();
    lights.sort_by(|a, b| {
        let far = |l: &Light| (Vec3::from_array(l.position) - camera.eye).length();
        far(a).total_cmp(&far(b))
    });
    out.lights = lights
        .into_iter()
        .take(MAX_EFFECT_LIGHTS)
        .map(|light| {
            let [x, y, z] = light.position;
            // `stamped_alpha` speaks the engine's game space (z up), SF2's `x, z, y`.
            let alpha = stamped_alpha([x, z, y], light.range, &|gx, gz| ground(gx, gz));
            EffectLight {
                pos: light.position,
                range: light.range,
                colour: [light.colour[0], light.colour[1], light.colour[2], alpha],
                draws: 1,
                boost: 1.0,
            }
        })
        .collect();
    out
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use sf_render::Camera;

    fn track(kind: &str, value: &str) -> String {
        format!(
            r#"<Track type="{kind}" length="1" dim="TimeAbsolute" mode="Loop"><Entry index="0" {value}/></Track>"#
        )
    }

    fn scalar(kind: &str, v: f32) -> String {
        track(kind, &format!(r#"value="{v}""#))
    }

    fn vector(kind: &str, v: [f32; 3]) -> String {
        track(
            kind,
            &format!(r#"value1="{}" value2="{}" value3="{}""#, v[0], v[1], v[2]),
        )
    }

    fn effect(elements: &str) -> Effect {
        let xml = format!(r#"<Effect name="t" length="1">{elements}</Effect>"#);
        sf2_effects::parse(xml.as_bytes(), None).unwrap()
    }

    fn emitter(tracks: &str, world: u8) -> String {
        format!(
            r#"<Element type="Emitter" resource="p.dds" particles="50" name="e">
               <Link parent="" slot="" destinationslot="None" world="{world}" floor="0" node="0" aim="0" span="0"/>{tracks}</Element>"#
        )
    }

    #[test]
    fn the_angles_apply_y_then_z_then_x_to_a_row() {
        let quarter = std::f32::consts::FRAC_PI_2;
        let close = |a: [f32; 3], b: [f32; 3]| {
            for k in 0..3 {
                assert!((a[k] - b[k]).abs() < 1e-5, "{a:?} vs {b:?}");
            }
        };
        // y alone turns x into z.
        close(
            rotate([1.0, 0.0, 0.0], [0.0, quarter, 0.0]),
            [0.0, 0.0, 1.0],
        );
        // z alone turns x into -y (x' = c x + s y, y' = c y - s x).
        close(
            rotate([1.0, 0.0, 0.0], [0.0, 0.0, quarter]),
            [0.0, -1.0, 0.0],
        );
        // x alone turns y into -z.
        close(
            rotate([0.0, 1.0, 0.0], [quarter, 0.0, 0.0]),
            [0.0, 0.0, -1.0],
        );
        // All three: x -y-> z -z-> z -x-> y.
        close(rotate([1.0, 0.0, 0.0], [quarter; 3]), [0.0, 1.0, 0.0]);
    }

    #[test]
    fn particles_are_born_over_the_length_and_the_frame_repeats() {
        let tracks = [
            scalar("Particles", 200.0),
            scalar("Phase Variance", 1.0),
            scalar("Start Size ", 0.5),
        ]
        .concat();
        let e = effect(&emitter(&tracks, 0));
        let instance = EffectInstance::new(&e, 7, Placement::default());
        let early = instance.evaluate(0.2).counts.particles;
        let half = instance.evaluate(0.5).counts.particles;
        let late = instance.evaluate(0.9).counts.particles;
        assert!(
            early > 10 && early < half && half < late,
            "{early} {half} {late}"
        );
        assert!((early as f32 / 200.0 - 0.2).abs() < 0.1, "{early}");
        assert_eq!(instance.evaluate(0.5), instance.evaluate(0.5));
        assert_ne!(
            instance.evaluate(0.5),
            EffectInstance::new(&e, 8, Placement::default()).evaluate(0.5)
        );
        // A one-shot is empty before its start and once every particle lived out.
        assert_eq!(instance.evaluate(2.5).counts.particles, 0);
        let mut looping = instance.clone();
        looping.looping = true;
        assert_eq!(looping.evaluate(2.5).counts.particles, 200);
    }

    #[test]
    fn force_speed_gravity_and_life_blends_move_a_particle() {
        let tracks = [
            scalar("Particles", 1.0),
            scalar("Force", 4.0),
            scalar("Speed Factor", 0.5),
            vector("Force Direction", [1.0, 0.0, 0.0]),
            vector("Force Gravity", [0.0, -2.0, 0.0]),
            vector("Start Color", [1.0, 0.0, 0.0]),
            vector("End Color", [0.0, 0.0, 1.0]),
            scalar("Start Size ", 1.0),
            scalar("End Size", 3.0),
            scalar("Start Alpha ", 1.0),
            scalar("End Alpha", 0.0),
        ]
        .concat();
        let e = effect(&emitter(&tracks, 0));
        let instance = EffectInstance::new(&e, 1, Placement::at([10.0, 0.0, 0.0]));
        let quad = instance.evaluate(0.5).quads.remove(0);
        // 2 u/s for 0.5 s, and half of -2 over 0.25 s^2.
        assert!((quad.centre[0] - 11.0).abs() < 1e-4, "{:?}", quad.centre);
        assert!((quad.centre[1] + 0.25).abs() < 1e-4, "{:?}", quad.centre);
        assert!((quad.half[0] - 2.0).abs() < 1e-4);
        assert_eq!(quad.colour, [0.5, 0.0, 0.5, 0.5]);
        assert_eq!(quad.blend, FxBlend::Add);
    }

    #[test]
    fn the_shape_value_names_the_texture_cell() {
        // Cell 13 of an 8x8 sheet is column 5, row 1.
        assert_eq!(cell_uv(13.0, 8, 8), [0.625, 0.125, 0.75, 0.25]);
        let tracks = [
            scalar("Particles", 60.0),
            scalar("Particle Texture Division", 3.0),
            scalar("Shape", 13.0),
            scalar("Shape2", 15.0),
            scalar("Shape3", 6.0),
        ]
        .concat();
        let e = effect(&emitter(&tracks, 0));
        let frame = EffectInstance::new(&e, 1, Placement::default()).evaluate(0.5);
        let mut seen: Vec<u32> = frame
            .quads
            .iter()
            .map(|q| (q.uv[0] * 8.0) as u32 + 8 * (q.uv[1] * 8.0) as u32)
            .collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen, vec![6, 13, 15]);
    }

    #[test]
    fn the_emitter_scale_flattens_the_burst() {
        let tracks = [
            scalar("Particles", 40.0),
            scalar("Force", 5.0),
            vector("Force Variance", [1.0, 1.0, 1.0]),
            vector("Scale", [1.0, 0.0, 1.0]),
        ]
        .concat();
        let e = effect(&emitter(&tracks, 0));
        let frame = EffectInstance::new(&e, 3, Placement::default()).evaluate(0.5);
        assert_eq!(frame.counts.particles, 40);
        assert!(frame.quads.iter().all(|q| q.centre[1] == 0.0));
        assert!(frame.quads.iter().any(|q| q.centre[0].abs() > 0.5));
    }

    #[test]
    fn world_particles_stay_where_they_were_born() {
        // The element moves from x 0 to x 8 half way through.
        let moving = r#"<Track type="Translate" length="1" dim="TimeAbsolute" mode="Clamp"><Entry index="0" value1="0" value2="0" value3="0"/><Entry index="0.5" value1="8" value2="0" value3="0"/></Track>"#;
        let tracks = format!("{}{moving}", scalar("Particles", 1.0));
        let at = |world: u8| {
            let e = effect(&emitter(&tracks, world));
            let frame = EffectInstance::new(&e, 1, Placement::default()).evaluate(0.9);
            frame.quads[0].centre[0]
        };
        assert_eq!(at(1), 0.0);
        assert_eq!(at(0), 8.0);
    }

    #[test]
    fn a_light_reads_its_radius_and_a_billboard_its_scale() {
        let light = format!(
            r#"<Element type="Light" range="3" name="l">{}{}{}</Element>"#,
            scalar("Light Range", 6.0),
            vector("Color", [1.0, 0.5, 0.25]),
            scalar("Radiance", 0.5),
        );
        let board = format!(
            r#"<Element type="Billboard" resource="b.dds" name="b">{}{}{}{}</Element>"#,
            vector("Scale", [2.0, 3.0, 1.0]),
            scalar("BlendMode", 771.0),
            scalar("Texture Division U", 2.0),
            scalar("Texture Division V", 1.0),
        );
        let not_drawn = r#"<Element type="Mesh" resource="m.drs"/><Element type="Decal" resource="d.dds"/><Element type="Satellite" resource="s.dds"/><Element type="AnimatedMesh" resource="a.drs"/>"#;
        let e = effect(&format!("{light}{board}{not_drawn}"));
        let frame = EffectInstance::new(&e, 1, Placement::at([1.0, 2.0, 3.0])).evaluate(0.1);
        assert_eq!(frame.lights.len(), 1);
        assert_eq!(frame.lights[0].range, 6.0);
        assert_eq!(frame.lights[0].colour, [0.5, 0.25, 0.125]);
        assert_eq!(frame.lights[0].position, [1.0, 2.0, 3.0]);
        let quad = &frame.quads[0];
        assert_eq!(quad.half, [2.0, 3.0]);
        assert_eq!(quad.blend, FxBlend::Add);
        assert_eq!(quad.uv, [0.0, 0.0, 0.25, 0.5]);
        let c = frame.counts;
        assert_eq!(
            (c.meshes, c.decals, c.satellites, c.animated_meshes),
            (1, 1, 1, 1)
        );
    }

    #[test]
    fn an_embedded_effect_carries_its_children_in_its_own_frame() {
        let inner = r#"<Element type="Light" range="2"/><Element type="Light" range="4"/>"#;
        let sub = format!(
            r#"<Element type="Effect" file="x.xml" embedded="1">{}{inner}</Element>"#,
            vector("Translate", [5.0, 0.0, 0.0])
        );
        let e = effect(&sub);
        let frame = EffectInstance::new(&e, 1, Placement::default()).evaluate(0.0);
        assert_eq!(frame.lights.len(), 2);
        assert!(frame.lights.iter().all(|l| l.position == [5.0, 0.0, 0.0]));
    }

    #[test]
    fn a_named_slot_without_a_position_is_counted_and_sits_at_the_figure() {
        let el = r#"<Element type="Light" range="2"><Link parent="Source" slot="SpellCastHand_L" destinationslot="None" world="0" floor="0" node="0" aim="0" span="0"/></Element>"#;
        let e = effect(el);
        let mut placement = Placement::at([1.0, 0.0, 0.0]);
        let missing = EffectInstance::new(&e, 1, placement.clone()).evaluate(0.0);
        assert_eq!(missing.counts.unresolved_slots, 1);
        assert_eq!(missing.lights[0].position, [1.0, 0.0, 0.0]);
        placement
            .source_slots
            .insert("SpellCastHand_L".to_string(), [2.0, 3.0, 4.0]);
        let found = EffectInstance::new(&e, 1, placement).evaluate(0.0);
        assert_eq!(found.counts.unresolved_slots, 0);
        assert_eq!(found.lights[0].position, [2.0, 3.0, 4.0]);
    }

    #[test]
    fn the_blend_numbers_are_the_loaders_pairs() {
        assert_eq!(FxBlend::particle(1), FxBlend::Add);
        assert_eq!(FxBlend::particle(5), FxBlend::Blend);
        assert_eq!(FxBlend::element(0x30B), FxBlend::Blend);
        assert_eq!(FxBlend::element(771), FxBlend::Add);
        assert_eq!(FxBlend::element(10), FxBlend::Unknown(10));
        assert_eq!(FxBlend::AddSoft.drawn_as(), Blend::Additive);
        assert_eq!(FxBlend::Subtract.drawn_as(), Blend::Alpha);
    }

    #[test]
    fn an_alpha_only_sheet_reads_as_white_with_that_alpha() {
        let mut dds = b"DDS ".to_vec();
        dds.resize(128, 0);
        for (at, v) in [(12, 1u32), (16, 2), (80, 2), (88, 8)] {
            dds[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        dds.extend([7u8, 200]);
        assert_eq!(
            alpha_only(&dds),
            Some((2, 1, vec![255, 255, 255, 7, 255, 255, 255, 200]))
        );
        dds.pop();
        assert_eq!(alpha_only(&dds), None);
    }

    #[test]
    fn a_batch_builds_two_triangles_a_quad_and_skips_unloaded_textures() {
        let tracks = [scalar("Particles", 3.0), scalar("Start Size ", 1.0)].concat();
        let e = effect(&format!(
            r#"{}<Element type="Light" range="2"/>"#,
            emitter(&tracks, 0)
        ));
        let frame = EffectInstance::new(&e, 1, Placement::default()).evaluate(0.0);
        let camera = Camera::look_at(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, Vec3::Y);
        let mut art = FxArt::default();
        let empty = batch(&frame, &art, &camera, &|_, _| 0.0);
        assert!(empty.vertices.is_empty());
        let mut tga = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 2, 0, 32, 8];
        tga.extend([255u8; 16]);
        art.load([&frame], &mut |path| {
            path.ends_with("p.dds").then(|| tga.clone())
        });
        assert_eq!(art.loaded(), 1);
        let full = batch(&frame, &art, &camera, &|_, _| 0.0);
        assert_eq!(full.vertices.len(), 18);
        assert_eq!(full.runs, vec![(Blend::Additive, 0, 18)]);
        assert_eq!(full.lights.len(), 1);
        assert_eq!(full.lights[0].range, 2.0);
    }
}
