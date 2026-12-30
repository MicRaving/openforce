// SPDX-License-Identifier: GPL-3.0-or-later
//! Ground traces (ours, `docs/spec/TRACES-01.md`): footprints in snow, sand and mud, scorch marks
//! after fire, blood after a blow. The original leaves none of them on the ground. Drawing only.
//!
//! A mark is a flat rectangle cut along the ground's own triangles and laid on them
//! ([`Mark::lay`]), so it never crosses a crease of the slope. A footprint stamps one of the
//! painted height pictures of [`crate::foot_shapes`] (128 x 128 texels, one texture layer per
//! shape and side); scorch marks and blood are made in the shader. The marks live in one vertex
//! buffer of fixed slots, a ring per [`Class`]: a new mark overwrites the oldest ([`Rings`]).
//! They multiply the finished ground ([`MULTIPLY_2X`]), so they take its light and shadow, and
//! are drawn after the ground and before everything blended over it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::figure_anim::ClipKind;
use crate::figure_model::{BoneLookup, FigureModel};
use crate::foot_shapes::FootShape;
use sf_map::ground::Ground;

/// The switch's default (TRACES-01-9): off until the owner has judged it live.
pub const DEFAULT_ON: bool = false;

static ENABLED: AtomicBool = AtomicBool::new(DEFAULT_ON);

/// Switch the traces on or off (`Graphic.GroundTraces`); off removes every mark at once.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Whether the traces are drawn.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// A ground that takes footprints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Soil {
    Snow,
    Sand,
    Mud,
}

impl Soil {
    /// The soil of a ground, `None` for one too hard for a print (TRACES-01-2).
    pub fn of_ground(ground: Ground) -> Option<Soil> {
        match ground {
            Ground::Snow => Some(Soil::Snow),
            Ground::Sand => Some(Soil::Sand),
            Ground::Mud => Some(Soil::Mud),
            Ground::Grass | Ground::Gravel | Ground::Stone | Ground::Earth => None,
        }
    }

    /// Game seconds a footprint lasts here.
    pub fn footprint_life(self) -> f32 {
        match self {
            Soil::Snow => 90.0,
            Soil::Mud => 70.0,
            Soil::Sand => 45.0,
        }
    }

    /// How strongly a footprint shows on this ground, as a factor on its press depth
    /// (`Mark::strength`; 1.0 leaves the press depth as painted). The owner's ruling of
    /// 2026-12-27: sand clearly stronger (its contrasty texture hid the print) and snow a
    /// little stronger; soft soil keeps today's strength until measured otherwise. After the
    /// averaged-height mip chain (step 5) sand was raised to its allowed maximum 2.5 so the
    /// soft oval reads on the contrasty sand at the owner's 4K play view.
    pub fn footprint_strength(self) -> f32 {
        match self {
            Soil::Snow => 1.3,
            Soil::Sand => 2.5,
            Soil::Mud => 1.0,
        }
    }
}

/// The soil of every map cell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SoilMap {
    side: usize,
    cells: Vec<Option<Soil>>,
}

impl SoilMap {
    /// The map's soils from its tile ids and each tile's ground mix: a cell has a soil when that
    /// soil makes up at least half of its tile's grounds.
    pub fn build(
        tiles: &[u8],
        side: usize,
        mixes: &[Vec<(crate::terrain_blend::Ground, f32)>],
    ) -> SoilMap {
        let mut known: BTreeMap<u8, Option<Soil>> = BTreeMap::new();
        let cells = tiles
            .iter()
            .take(side.saturating_mul(side))
            .map(|tile| {
                *known
                    .entry(*tile)
                    .or_insert_with(|| soil_of_mix(mixes.get(usize::from(*tile))?))
            })
            .collect();
        SoilMap { side, cells }
    }

    /// The soil of cell `(x, y)`; `None` for any other ground and off the map.
    pub fn at(&self, x: u16, y: u16) -> Option<Soil> {
        let (x, y) = (usize::from(x), usize::from(y));
        if x >= self.side || y >= self.side {
            return None;
        }
        self.cells.get(y * self.side + x).copied().flatten()
    }
}

fn soil_of_mix(mix: &[(crate::terrain_blend::Ground, f32)]) -> Option<Soil> {
    let (ground, share) = crate::terrain_blend::walked_ground(mix)?;
    Soil::of_ground(ground).filter(|_| share >= 0.5)
}

/// What a mark looks like; the number is the shader's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Shape {
    /// A footprint: its shape is the stamp layer (`Mark::stamp`), not this number.
    Foot = 0,
    Scorch = 3,
    /// Drops thrown by a blow.
    Splat = 4,
    /// What spreads under a body.
    Pool = 5,
}

impl Shape {
    pub fn class(self) -> Class {
        match self {
            Shape::Foot => Class::Foot,
            Shape::Scorch => Class::Scorch,
            Shape::Splat | Shape::Pool => Class::Blood,
        }
    }
}

/// The three rings, in the order they are drawn: a foot treads into blood and ash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Scorch = 0,
    Blood = 1,
    Foot = 2,
}

/// The classes in draw order.
pub const CLASSES: [Class; 3] = [Class::Scorch, Class::Blood, Class::Foot];

impl Class {
    /// How many marks the class holds at once.
    pub const fn slots(self) -> usize {
        match self {
            Class::Scorch => 32,
            Class::Blood => 192,
            Class::Foot => 2048,
        }
    }

    /// The vertices one mark may take; a mark cut into more is not made.
    pub const fn slot_vertices(self) -> usize {
        match self {
            Class::Scorch => 576,
            Class::Blood => 144,
            Class::Foot => 48,
        }
    }

    /// The class's first vertex in the shared buffer.
    const fn base(self) -> usize {
        let scorch = Class::Scorch.slots() * Class::Scorch.slot_vertices();
        match self {
            Class::Scorch => 0,
            Class::Blood => scorch,
            Class::Foot => scorch + Class::Blood.slots() * Class::Blood.slot_vertices(),
        }
    }
}

const TOTAL_VERTICES: usize =
    Class::Foot.base() + Class::Foot.slots() * Class::Foot.slot_vertices();

/// The vertex buffer's size, the whole GPU memory of the marks (the shape texture and a uniform
/// row aside).
pub const BUFFER_BYTES: u64 = (TOTAL_VERTICES * std::mem::size_of::<MarkVertex>()) as u64;

/// The largest half side a scorch mark may have, renderer units: more would not fit its slot.
pub const MAX_SCORCH_HALF: f32 = 4.5;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MarkVertex {
    pub position: [f32; 3],
    /// The place in the mark, -1..1: x across, y along.
    pub local: [i16; 2],
    /// The mark's own forward direction in the renderer's `(x, z)`.
    pub axis: [i16; 2],
    /// Shape, soil (or 1 for red blood), seed, strength.
    pub look: [u8; 4],
    /// A footprint's shape texture layer plus one (`FootShape::layer` + 1); 0 for scorch and
    /// blood marks.
    pub foot: u32,
    /// When it begins, on the traces' clock, and how long it lasts, seconds.
    pub born: f32,
    pub life: f32,
}

/// A mark's strength is carried in `look.w` in units of 1/[`STRENGTH_UNIT`], up to
/// [`STRENGTH_MAX`] (a footprint's ground factor; 1.0 is the painted press depth).
pub const STRENGTH_UNIT: f32 = 64.0;
/// The largest strength `look.w` can carry (255 / 64).
pub const STRENGTH_MAX: f32 = 3.0;

/// A mark to lay on the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub shape: Shape,
    /// The centre, renderer `(x, z)`.
    pub at: [f32; 2],
    /// Which way it points, radians from `x` towards `z`.
    pub heading: f32,
    /// Half its width and half its length, renderer units.
    pub half: [f32; 2],
    /// A footprint's soil; `None` prints only where snow lies ([`Laid::needs_snow`]).
    pub soil: Option<Soil>,
    /// Red blood; black otherwise.
    pub red: bool,
    pub seed: u8,
    /// How strongly it shows, 0..1.
    pub strength: f32,
    /// When it begins, on the traces' clock, seconds.
    pub born: f32,
    pub life: f32,
    /// A footprint's shape: the texture layer of [`crate::foot_shapes`] plus one; 0 for the other
    /// marks.
    pub stamp: u32,
}

/// A mark cut and laid, ready for its slot.
#[derive(Clone, Debug, PartialEq)]
pub struct Laid {
    pub class: Class,
    pub at: [f32; 2],
    /// A footprint on a ground that is none of the soils: the renderer keeps it only where the
    /// weather's snow lies.
    pub needs_snow: bool,
    pub end: f32,
    pub vertices: Vec<MarkVertex>,
}

impl Mark {
    /// Cut the mark along the ground's triangles and lay each piece on its own triangle's plane,
    /// [`crate::objects::DECAL_LIFT`] above it. `ground` is the drawn ground's height. `None` when
    /// a number is not finite or the pieces do not fit the class's slot.
    pub fn lay(&self, ground: impl Fn(f32, f32) -> f32) -> Option<Laid> {
        let class = self.shape.class();
        let (sin, cos) = self.heading.sin_cos();
        let [cx, cz] = self.at;
        let [hw, hl] = self.half;
        if !(cx.is_finite() && cz.is_finite() && sin.is_finite() && self.born.is_finite())
            || !(hw > 0.0 && hl > 0.0 && hw < 64.0 && hl < 64.0)
        {
            return None;
        }
        // Forward is (cos, sin), across is (sin, -cos).
        let corner = |x: f32, y: f32| {
            (
                cx + sin * x * hw + cos * y * hl,
                cz - cos * x * hw + sin * y * hl,
            )
        };
        let quad = [
            corner(-1.0, -1.0),
            corner(1.0, -1.0),
            corner(1.0, 1.0),
            corner(-1.0, 1.0),
        ];
        let snorm = |v: f32| (v.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        let look = [
            self.shape as u8,
            match class {
                Class::Foot => self.soil.map_or(0, |s| s as u8),
                _ => u8::from(self.red),
            },
            self.seed,
            (self.strength.clamp(0.0, STRENGTH_MAX) * STRENGTH_UNIT).round() as u8,
        ];
        let vertex = |(x, z): (f32, f32)| {
            let (dx, dz) = (x - cx, z - cz);
            MarkVertex {
                position: [x, ground(x, z) + crate::objects::DECAL_LIFT, z],
                local: [
                    snorm((dx * sin - dz * cos) / hw),
                    snorm((dx * cos + dz * sin) / hl),
                ],
                axis: [snorm(cos), snorm(sin)],
                look,
                foot: if class == Class::Foot { self.stamp } else { 0 },
                born: self.born,
                life: self.life,
            }
        };
        let mut vertices = Vec::new();
        for piece in crate::objects::ground_cut(&quad) {
            let mut corners = piece.into_iter().map(vertex);
            let (Some(first), Some(mut last)) = (corners.next(), corners.next()) else {
                continue;
            };
            for next in corners {
                vertices.extend_from_slice(&[first, last, next]);
                last = next;
            }
        }
        if vertices.is_empty() || vertices.len() > class.slot_vertices() {
            return None;
        }
        Some(Laid {
            class,
            at: self.at,
            needs_snow: class == Class::Foot && self.soil.is_none(),
            end: self.born + self.life,
            vertices,
        })
    }
}

/// What a frame hands the renderer.
#[derive(Clone, Debug, Default)]
pub struct MarkFrame {
    /// The traces' clock, seconds of game time.
    pub now: f32,
    /// Forget every mark first (another game, a loaded one).
    pub reset: bool,
    pub fresh: Vec<Laid>,
    /// Renderer `(x, z)` rectangles `[x0, z0, x1, z1]` whose ground moved: marks there go.
    pub cleared: Vec<[f32; 4]>,
}

/// One class's ring. Marks are numbered in the order they came; mark `n` is in slot `n % slots`.
#[derive(Debug, Default)]
struct Ring {
    first: u64,
    next: u64,
    marks: Vec<Option<Held>>,
}

#[derive(Clone, Copy, Debug)]
struct Held {
    at: [f32; 2],
    born: f32,
    end: f32,
}

impl Ring {
    fn slot(&self, n: u64) -> usize {
        (n % self.marks.len().max(1) as u64) as usize
    }

    fn held(&self, n: u64) -> Option<Held> {
        self.marks.get(self.slot(n)).copied().flatten()
    }
}

/// Which slot holds what. Pure bookkeeping: every write to the buffer goes through `write`.
#[derive(Debug)]
pub struct Rings {
    rings: [Ring; 3],
}

impl Default for Rings {
    fn default() -> Self {
        Self {
            rings: CLASSES.map(|c| Ring {
                marks: vec![None; c.slots()],
                ..Ring::default()
            }),
        }
    }
}

impl Rings {
    fn ring(&mut self, class: Class) -> &mut Ring {
        let [scorch, blood, foot] = &mut self.rings;
        match class {
            Class::Scorch => scorch,
            Class::Blood => blood,
            Class::Foot => foot,
        }
    }

    fn view(&self, class: Class) -> &Ring {
        let [scorch, blood, foot] = &self.rings;
        match class {
            Class::Scorch => scorch,
            Class::Blood => blood,
            Class::Foot => foot,
        }
    }

    /// Take a frame in. `snowy` says whether the weather's snow lies at a place; `write` gets the
    /// first vertex and the vertices of every slot that changed.
    pub fn take(
        &mut self,
        frame: &MarkFrame,
        snowy: impl Fn([f32; 2]) -> bool,
        mut write: impl FnMut(usize, &[MarkVertex]),
    ) {
        if frame.reset {
            *self = Rings::default();
        }
        for class in CLASSES {
            let blank = vec![MarkVertex::default(); class.slot_vertices()];
            let ring = self.ring(class);
            for (slot, mark) in ring.marks.iter_mut().enumerate() {
                let gone = mark.is_some_and(|m| {
                    frame.cleared.iter().any(|[x0, z0, x1, z1]| {
                        (*x0..=*x1).contains(&m.at[0]) && (*z0..=*z1).contains(&m.at[1])
                    })
                });
                if gone {
                    *mark = None;
                    write(class.base() + slot * class.slot_vertices(), &blank);
                }
            }
        }
        for laid in &frame.fresh {
            if laid.vertices.len() > laid.class.slot_vertices()
                || (laid.needs_snow && !snowy(laid.at))
            {
                continue;
            }
            let class = laid.class;
            let ring = self.ring(class);
            let slot = ring.slot(ring.next);
            if let Some(mark) = ring.marks.get_mut(slot) {
                *mark = Some(Held {
                    at: laid.at,
                    born: laid.vertices.first().map_or(frame.now, |v| v.born),
                    end: laid.end,
                });
            }
            ring.next += 1;
            ring.first = ring
                .first
                .max(ring.next.saturating_sub(class.slots() as u64));
            // The whole slot is written: what the last mark left behind it must go.
            let mut vertices = laid.vertices.clone();
            vertices.resize(class.slot_vertices(), MarkVertex::default());
            write(class.base() + slot * class.slot_vertices(), &vertices);
        }
        for class in CLASSES {
            let ring = self.ring(class);
            while ring.first < ring.next && ring.held(ring.first).is_none_or(|m| m.end <= frame.now)
            {
                ring.first += 1;
            }
        }
    }

    /// The vertex ranges to draw, one or two a class (the ring wraps), none for an empty class.
    pub fn ranges(&self) -> Vec<std::ops::Range<u32>> {
        let mut out = Vec::new();
        for class in CLASSES {
            let ring = self.view(class);
            let count = (ring.next - ring.first) as usize;
            if count == 0 {
                continue;
            }
            let from = ring.slot(ring.first);
            let head = count.min(class.slots() - from);
            let mut push = |slot: usize, slots: usize| {
                let first = class.base() + slot * class.slot_vertices();
                out.push(first as u32..(first + slots * class.slot_vertices()) as u32);
            };
            push(from, head);
            if count > head {
                push(0, count - head);
            }
        }
        out
    }

    /// How many marks each class holds now, in draw order.
    pub fn counts(&self) -> [u32; 3] {
        CLASSES.map(|c| {
            let ring = self.view(c);
            (ring.first..ring.next)
                .filter(|n| ring.held(*n).is_some())
                .count() as u32
        })
    }

    /// The birth times a class's oldest marks fade out between while its ring is nearly full, so a
    /// mark is already gone when its slot is taken; far in the past while there is room.
    pub fn crowding(&self, class: Class) -> [f32; 2] {
        const ROOM: [f32; 2] = [-2.0e9, -1.0e9];
        let ring = self.view(class);
        let slots = class.slots() as u64;
        let count = ring.next - ring.first;
        let band = slots / 8;
        if count + band <= slots {
            return ROOM;
        }
        // How deep into the band the ring is filled: the fade grows with it instead of starting.
        let over = count + band - slots;
        let born = |n: u64| (n..ring.next).find_map(|n| ring.held(n)).map(|m| m.born);
        match (born(ring.first), born(ring.first + over)) {
            (Some(lo), Some(hi)) if hi > lo => [lo, hi],
            _ => ROOM,
        }
    }
}

/// `2 * source * destination`: half grey leaves the ground as it is, darker darkens it and lighter
/// lifts it to at most twice its light.
pub const MULTIPLY_2X: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Dst,
        dst_factor: wgpu::BlendFactor::Src,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// The uniform of the pass: the clock, then each class's crowding.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Row {
    clock: [f32; 4],
    crowding: [[f32; 4]; 3],
}

static LAST_COUNTS: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
static LAST_DRAWS: AtomicU32 = AtomicU32::new(0);

/// The `render.traces` probe: the marks held (scorch, blood, footprints) and the last frame's
/// draws.
pub fn last_stats() -> ([u32; 3], u32) {
    let [a, b, c] = &LAST_COUNTS;
    (
        [a, b, c].map(|v| v.load(Ordering::Relaxed)),
        LAST_DRAWS.load(Ordering::Relaxed),
    )
}

/// The marks' buffer with what stands in it. The buffer is made with the first mark, so a game
/// with the switch off holds no memory for it.
#[derive(Default)]
struct Store {
    rings: Rings,
    buffer: Option<wgpu::Buffer>,
}

/// The marks' pass.
pub struct MarksGpu {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    row: wgpu::Buffer,
    /// The foot-shape height pictures: 128 x 128 texels with a zero-border mip chain, one
    /// layer per shape and side.
    shapes: wgpu::Texture,
    /// The pictures went up into this renderer's texture (once).
    shapes_uploaded: bool,
    store: Store,
    ranges: Vec<std::ops::Range<u32>>,
}

/// One texel row of a height picture as `write_texture` wants it (256-byte rows).
const SHAPE_ROW: usize = 256;
const SHAPE_SIDE: usize = crate::foot_shapes::SHAPE_SIZE as usize;

fn upload_mip(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    layer: u32,
    mip: u32,
    side: usize,
    pixels: &[u8],
) {
    let mut data = [0u8; SHAPE_ROW * SHAPE_SIDE];
    for (row, texels) in pixels.chunks_exact(side).enumerate() {
        if let Some(slot) = data.get_mut(row * SHAPE_ROW..row * SHAPE_ROW + side) {
            slot.copy_from_slice(texels);
        }
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: mip,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        data.get(..SHAPE_ROW * side).unwrap_or(data.as_slice()),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SHAPE_ROW as u32),
            rows_per_image: Some(side as u32),
        },
        wgpu::Extent3d {
            width: side as u32,
            height: side as u32,
            depth_or_array_layers: 1,
        },
    );
}

impl MarksGpu {
    pub fn new(
        device: &wgpu::Device,
        frame_bgl: &wgpu::BindGroupLayout,
        target_format: wgpu::TextureFormat,
        samples: u32,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render ground marks"),
            source: wgpu::ShaderSource::Wgsl(MARKS_WGSL.into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render ground marks layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render ground marks pipeline layout"),
            bind_group_layouts: &[Some(frame_bgl), Some(&bgl)],
            immediate_size: 0,
        });
        // The offsets follow `MarkVertex`: `foot` sits before `born` in the struct but is the
        // shader's location 5, so the array is written out rather than by `vertex_attr_array!`.
        const ATTRS: [wgpu::VertexAttribute; 6] = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Snorm16x2,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Snorm16x2,
                offset: 16,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint8x4,
                offset: 20,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 28,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 24,
                shader_location: 5,
            },
        ];
        let attributes = ATTRS;
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render ground marks pass"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_mark"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<MarkVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_mark"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(MULTIPLY_2X),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            // The ground draws one depth step back (`gpu::TERRAIN_DEPTH_BIAS`) and the mark lies a
            // centimetre up on the ground's own triangles: it needs no bias of its own.
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let row = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render ground marks row"),
            size: std::mem::size_of::<Row>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shapes = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render foot shapes"),
            size: wgpu::Extent3d {
                width: crate::foot_shapes::SHAPE_SIZE,
                height: crate::foot_shapes::SHAPE_SIZE,
                depth_or_array_layers: crate::foot_shapes::SHAPE_LAYERS,
            },
            mip_level_count: crate::foot_shapes::SHAPE_MIP_LEVELS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let shapes_view = shapes.create_view(&wgpu::TextureViewDescriptor {
            label: Some("sf-render foot shapes view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render foot shape sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            // Grazing ground: the print's length and width cover very different numbers of
            // screen pixels, so anisotropic taps keep the close-up along its length while the
            // mip chain still averages a small distant print.
            anisotropy_clamp: crate::gpu::anisotropy_in_effect(),
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render ground marks"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: row.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&shapes_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        Self {
            pipeline,
            bind_group,
            row,
            shapes,
            shapes_uploaded: false,
            store: Store::default(),
            ranges: Vec::new(),
        }
    }

    /// Take a frame's marks in. `None` - a frame the game did not make (a menu over a kept
    /// picture) - leaves everything as it stands; a reset without new marks (the switch is off)
    /// gives the memory back.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: Option<&MarkFrame>,
        snowy: impl Fn([f32; 2]) -> bool,
    ) {
        let Some(frame) = frame else {
            return;
        };
        if frame.reset && frame.fresh.is_empty() {
            if self.store.buffer.is_some() {
                self.store = Store::default();
                self.ranges.clear();
            }
            self.note();
            return;
        }
        if !self.shapes_uploaded {
            for layer in 0..crate::foot_shapes::SHAPE_LAYERS {
                if let Some(mips) = crate::foot_shapes::FootShape::layer_mips(layer) {
                    for (mip, pixels) in mips.iter().enumerate() {
                        let side = (crate::foot_shapes::SHAPE_SIZE >> mip) as usize;
                        upload_mip(queue, &self.shapes, layer, mip as u32, side, pixels);
                    }
                }
            }
            self.shapes_uploaded = true;
        }
        if self.store.buffer.is_none() && !frame.fresh.is_empty() {
            self.store.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sf-render ground marks"),
                size: BUFFER_BYTES,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let Store { rings, buffer } = &mut self.store;
        rings.take(frame, snowy, |first, vertices| {
            if let Some(buffer) = buffer.as_ref() {
                let at = (first * std::mem::size_of::<MarkVertex>()) as u64;
                queue.write_buffer(buffer, at, bytemuck::cast_slice(vertices));
            }
        });
        self.ranges = rings.ranges();
        if !self.ranges.is_empty() {
            let row = Row {
                clock: [frame.now, 0.0, 0.0, 0.0],
                crowding: CLASSES.map(|c| {
                    let [lo, hi] = rings.crowding(c);
                    [lo, hi, 0.0, 0.0]
                }),
            };
            queue.write_buffer(&self.row, 0, bytemuck::bytes_of(&row));
        }
        self.note();
    }

    fn note(&self) {
        for (cell, n) in LAST_COUNTS.iter().zip(self.store.rings.counts()) {
            cell.store(n, Ordering::Relaxed);
        }
        LAST_DRAWS.store(self.ranges.len() as u32, Ordering::Relaxed);
    }

    /// Keep the marks of `old`, the renderer of the same map on the same device. The new
    /// renderer's shape texture is filled again on its first frame (`update`).
    pub fn take_over(&mut self, old: &mut MarksGpu) {
        std::mem::swap(&mut self.store, &mut old.store);
        self.ranges = std::mem::take(&mut old.ranges);
        self.shapes_uploaded = false;
    }

    /// Draw the marks; returns the draws and the triangles. Binds its own pipeline, group 1 and
    /// vertex buffer 0, and nothing at all when no mark lives.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, frame: &wgpu::BindGroup) -> (u32, u64) {
        let Some(buffer) = self
            .store
            .buffer
            .as_ref()
            .filter(|_| !self.ranges.is_empty())
        else {
            return (0, 0);
        };
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(1, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        let mut triangles = 0;
        for range in &self.ranges {
            triangles += u64::from(range.end - range.start) / 3;
            pass.draw(range.clone(), 0..1);
        }
        (self.ranges.len() as u32, triangles)
    }
}

/// The picture coordinate (`0..1`, row 0 the toes) the marks' shader reads for a footprint at
/// the mark-local point `p` (`-1..1`: x across, y along, +y the heading). The shader's
/// `stamped` uses this same formula; the direction test checks it against `MARKS_WGSL`.
pub fn stamp_uv(p: [f32; 2]) -> [f32; 2] {
    [0.5 - 0.5 * p[0], 0.5 - 0.5 * p[1]]
}

/// The inverse of [`stamp_uv`]: the mark-local point of a picture point `uv` (`0..1`).
pub fn stamp_p(uv: [f32; 2]) -> [f32; 2] {
    [1.0 - 2.0 * uv[0], 1.0 - 2.0 * uv[1]]
}

/// The marks' shader: footprints stamp the painted height pictures; scorch marks and blood are
/// made from the place in the mark and its seed.
pub const MARKS_WGSL: &str = r#"
// The prefix of the shared `Frame` (shaders.rs) up to the eye: the rows are positional.
struct Frame {
    view_proj: mat4x4<f32>,
    light_vp: mat4x4<f32>,
    sun_dir: vec4<f32>,
    ambient: vec4<f32>,
    directed: vec4<f32>,
    map_sun: vec4<f32>,
    map_sky: vec4<f32>,
    terrain: vec4<f32>,
    terrain2: vec4<f32>,
    ground: vec4<f32>,
    eye: vec4<f32>,
};
@group(0) @binding(0) var<uniform> frame: Frame;

// The clock (x), then per class the birth times its oldest marks fade between.
struct Marks { clock: vec4<f32>, crowding: array<vec4<f32>, 3> };
@group(1) @binding(0) var<uniform> marks: Marks;
// The foot-shape height pictures: 128 x 128 press depth per layer (TRACES-01-10).
@group(1) @binding(1) var shapes: texture_2d_array<f32>;
@group(1) @binding(2) var shape_sampler: sampler;

struct Mark {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec2<f32>,
    // The direction to the sun in the mark's own axes, scaled down as the sun sets.
    @location(1) @interpolate(flat) sun: vec2<f32>,
    // Shape, soil or blood colour, seed.
    @location(2) @interpolate(flat) look: vec3<f32>,
    // How strongly it shows, and its age in seconds.
    @location(3) shown: vec2<f32>,
    // The footprint's shape layer plus one; 0 for scorch and blood.
    @location(4) @interpolate(flat) foot: u32,
};

@vertex
fn vs_mark(
    @location(0) position: vec3<f32>,
    @location(1) local: vec2<f32>,
    @location(2) axis: vec2<f32>,
    @location(3) look: vec4<u32>,
    @location(4) time: vec2<f32>,
    @location(5) foot: u32,
) -> Mark {
    var out: Mark;
    let shape = look.x;
    var class_of = 2u;
    if (shape == 3u) { class_of = 0u; } else if (shape > 3u) { class_of = 1u; }
    let age = marks.clock.x - time.x;
    let crowd = marks.crowding[class_of];
    // A mark appears within a moment, holds and fades over the last two fifths of its life.
    // Strength is in units of 1/64 (up to 3), so a footprint's ground factor can exceed 1.
    var shown = f32(look.w) / 64.0;
    shown = shown * smoothstep(0.0, 0.25, age) * (1.0 - smoothstep(time.y * 0.6, time.y, age));
    shown = shown * smoothstep(crowd.x, crowd.y, time.x);
    // Out before the distance fog closes in; small marks first.
    let away = distance(position, frame.eye.xyz);
    if (class_of == 2u) {
        shown = shown * (1.0 - smoothstep(45.0, 80.0, away));
    } else {
        shown = shown * (1.0 - smoothstep(100.0, 160.0, away));
    }
    let to_sun = normalize(frame.sun_dir.xyz);
    let across = vec2<f32>(axis.y, -axis.x);
    out.sun = vec2<f32>(dot(to_sun.xz, across), dot(to_sun.xz, axis))
        * smoothstep(0.0, 0.15, to_sun.y);
    out.local = local;
    out.look = vec3<f32>(vec3<u32>(look.xyz));
    out.shown = vec2<f32>(shown, age);
    out.foot = foot;
    out.clip = frame.view_proj * vec4<f32>(position, 1.0);
    if (shown <= 0.002) {
        // Every corner of a mark that is gone lands on one point: nothing is rasterised.
        out.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    }
    return out;
}

fn hash2(p: vec2<f32>) -> f32 {
    var q = fract(vec3<f32>(p.xyx) * 0.1031);
    q = q + dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = mix(hash2(i), hash2(i + vec2<f32>(1.0, 0.0)), u.x);
    let b = mix(hash2(i + vec2<f32>(0.0, 1.0)), hash2(i + vec2<f32>(1.0, 1.0)), u.x);
    return mix(a, b, u.y);
}

// The press depth of the footprint at `p` (the mark's local -1..1: x across, y along); 0
// outside the stamp or with no layer. Local +y is the heading; local +x is across to the
// left of travel, so the picture is read with x flipped (its right column, the big toe of a
// left foot, lies on the right of travel) and its top (toes, row 0, uv.y 0) at positive y.
// Sampled with the screen-space picture gradients over the zero-border mip chain, so a small
// print reads the averaged heights of the right mip level instead of one aliased texel.
fn stamped(p: vec2<f32>, layer: i32, grad_x: vec2<f32>, grad_y: vec2<f32>) -> f32 {
    if (p.x < -1.0 || p.x > 1.0 || p.y < -1.0 || p.y > 1.0 || layer < 0) {
        return 0.0;
    }
    let uv = vec2<f32>(0.5 - 0.5 * p.x, 0.5 - 0.5 * p.y);
    return textureSampleGrad(shapes, shape_sampler, uv, layer, grad_x, grad_y).r;
}

@fragment
fn fs_mark(in: Mark) -> @location(0) vec4<f32> {
    let p = in.local;
    let size = max(fwidth(p.x), fwidth(p.y));
    // A slight sharpening bias (-0.4 mip) on the proper screen gradients: the close-up views
    // stay within 2 levels of the full-resolution picture while a distant print still averages
    // several texels per pixel.
    let grad_x = -0.375 * dpdx(p);
    let grad_y = -0.375 * dpdy(p);
    let shape = u32(in.look.x + 0.5);
    let kind = u32(in.look.y + 0.5);
    let seed = vec2<f32>(in.look.z * 1.7, in.look.z * 0.61);
    // What the ground is multiplied by.
    var tint = vec3<f32>(1.0);
    var cover = 0.0;
    if (shape < 3u) {
        var floor_tint = vec3<f32>(0.70, 0.77, 0.88);
        if (kind == 1u) { floor_tint = vec3<f32>(0.74, 0.70, 0.64); }
        if (kind == 2u) { floor_tint = vec3<f32>(0.58, 0.55, 0.52); }
        let step = in.sun * 0.17;
        let layer = i32(in.foot) - 1;
        let d = stamped(p, layer, grad_x, grad_y);
        // The wall towards the sun lies in shadow, the one across from it catches the light.
        // The pressed-in relief fades out as the mip chain averages the picture away; the
        // inner darkening d stays.
        let wall_raw = stamped(p - step, layer, grad_x, grad_y)
            - stamped(p + step, layer, grad_x, grad_y);
        // The anisotropic LOD follows the smaller screen footprint of the two axes (the
        // smallest singular value of the uv Jacobian): a close-up on the grazing ground is
        // sharp along the print's length, only a small distant print is averaged away.
        let gxx = dot(grad_x, grad_x);
        let gxy = dot(grad_x, grad_y);
        let gyy = dot(grad_y, grad_y);
        let minor = 0.5 * (gxx + gyy - sqrt(max((gxx - gyy) * (gxx - gyy) + 4.0 * gxy * gxy, 0.0)));
        let texels_per_px = 128.0 * sqrt(max(minor, 0.0));
        let foot_lod = log2(max(texels_per_px, 1.0));
        let relief_fade = 1.0 - smoothstep(1.0, 4.0, foot_lod);
        let wall = wall_raw * relief_fade;
        let relief = 1.0 - 0.34 * max(wall, 0.0) + 0.30 * max(-wall, 0.0);
        // The ground's print strength scales the darkening (the deficit from white), so 2x
        // gives twice the levels of 1x; the press depth still shapes the edges. On snow the
        // mip-averaged small print gets a little extra strength (owner: stronger snow, while
        // the close-up cameras stay at the accepted 1.3): the extra follows the mip level,
        // none when the print is sharp on screen and up to 0.7 at the play view (2.0 total).
        var strength = in.shown.x;
        if (kind == 0u) {
            let lift = 0.7 * smoothstep(1.0, 1.5, foot_lod);
            strength = in.shown.x * (1.0 + lift / 1.3);
        }
        let press = clamp(d * strength, 0.0, 2.5);
        tint = max(vec3<f32>(1.0) - (vec3<f32>(1.0) - floor_tint) * press, vec3<f32>(0.02)) * relief;
        // Sub-pixel fade only where a print is really below a pixel: full down to a 2 px
        // across (fwidth 1), gone at about 2.5 (under a pixel across).
        cover = 1.0 - smoothstep(1.0, 2.5, size);
    } else if (shape == 3u) {
        let r = length(p);
        let n = noise(p * 3.1 + seed) * 0.65 + noise(p * 8.3 + seed) * 0.35;
        cover = 1.0 - smoothstep(0.42, 0.92, r + (n - 0.5) * 0.55);
        let ash = smoothstep(0.62, 0.80, noise(p * 13.0 + seed)) * 0.16;
        let burnt = mix(0.16, 0.52, smoothstep(0.15, 0.85, r + (n - 0.5) * 0.3)) + ash;
        tint = vec3<f32>(burnt, burnt * 0.94, burnt * 0.88);
    } else {
        let r = length(p);
        let n = noise(p * 2.3 + seed) * 0.6 + noise(p * 5.9 + seed) * 0.4;
        if (shape == 4u) {
            let t = (1.0 - r) * 0.85 + (n - 0.5) * 1.5 - 0.42;
            cover = smoothstep(0.0, 0.10, t) * (1.0 - smoothstep(0.86, 1.0, r));
        } else {
            // The pool spreads for some seconds.
            let spread = 0.22 + 0.78 * (1.0 - exp(-max(in.shown.y, 0.0) / 3.5));
            cover = 1.0 - smoothstep(0.74, 0.82, r / spread + (n - 0.5) * 0.42);
        }
        if (kind == 1u) {
            // Red blood keeps the ground's red and takes the rest; it browns as it dries.
            let dry = smoothstep(8.0, 45.0, in.shown.y);
            tint = mix(vec3<f32>(0.56, 0.035, 0.03), vec3<f32>(0.30, 0.075, 0.05), dry);
        } else {
            tint = vec3<f32>(0.13, 0.14, 0.15);
        }
        cover = cover * 0.92;
    }
    let a = clamp(cover * in.shown.x, 0.0, 1.0);
    return vec4<f32>(mix(vec3<f32>(1.0), tint, a) * 0.5, 1.0);
}
"#;

/// Where a foot stands in the walk clip: which side it is on decides the shape's left or right
/// picture. The size and place are the approved ones (from the foot and toe bones).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    /// The clip time it stands at, as a share of the clip, 0..1.
    pub phase: f32,
    /// The print's centre from the figure's own place, mesh axes (not turned), model size in.
    pub at: [f32; 2],
    /// Half the print's width and length.
    pub half: [f32; 2],
    /// True for the left foot (limbs `L Foot`, `L Hand`), false for the right.
    pub left: bool,
}

/// How many moments of the walk clip are looked at for its foot contacts.
const CONTACT_SAMPLES: usize = 24;
/// A foot that never comes this near the ground belongs to a figure that flies.
const CONTACT_REACH: f32 = 0.24;
/// A foot that lifts less than this over the clip does not step: a gliding ghost.
const CONTACT_LIFT: f32 = 0.03;
/// The bones of each limb: the two feet, then a four-legged figure's two hands.
const LIMB_BONES: [[&str; 2]; 4] = [
    ["L Foot", "L Toe0"],
    ["R Foot", "R Toe0"],
    ["L Hand", ""],
    ["R Hand", ""],
];

/// The foot contacts of the walk clip `kind` of `model`, from its own foot bones: the moment
/// each foot is lowest. `extent` is the figure's drawn size, for a rig without toes. Empty for a
/// figure that flies, glides, or has no feet by the names the shipped skeletons use.
pub fn contacts(
    model: &FigureModel,
    kind: ClipKind,
    extent: f32,
    shape: FootShape,
) -> Vec<Contact> {
    let Some((kind, clip)) = model.clip(kind) else {
        return Vec::new();
    };
    let duration = clip.duration;
    if !(duration.is_finite() && duration > 0.0) {
        return Vec::new();
    }
    let lookups: Vec<BoneLookup<'_>> = LIMB_BONES
        .iter()
        .flat_map(|names| {
            names
                .iter()
                .filter(|n| !n.is_empty())
                .map(|n| BoneLookup::Name(n))
        })
        .collect();
    let samples: Vec<Vec<Option<[f32; 3]>>> = (0..CONTACT_SAMPLES)
        .map(|i| {
            let t = duration * i as f32 / CONTACT_SAMPLES as f32;
            model.bone_points(Some(kind), t, &lookups)
        })
        .collect();
    // Where each limb's bones start in the flat lookup list: feet have heel and toe, hands one.
    let starts: [usize; 4] = [0, 2, 4, 5];
    let limbs: Vec<Limb> = (0..4)
        .map(|limb| {
            let start = starts.get(limb).copied().unwrap_or(0);
            let two = limb < 2;
            samples
                .iter()
                .map(|s| {
                    let bone = |k: usize| s.get(start + k).copied().flatten();
                    bone(0).map(|heel| (heel, if two { bone(1).unwrap_or(heel) } else { heel }))
                })
                .collect()
        })
        .collect();
    let reach = CONTACT_REACH.max(extent * 0.12);
    // Hands tread only on a four-legged rig: a biped's never come near the ground as it walks.
    let paws = limbs.iter().skip(2).all(|l| {
        treads(l, reach)
            .first()
            .is_some_and(|(_, _, lift)| *lift > CONTACT_LIFT)
    });
    // The approved sizes: a two-legged print is the boot-like oval (length from the sole
    // bones, narrower), a four-legged one the wide paw or hoof (from the figure's size).
    // The horizontal heel-toe distance changes with the foot's pitch through the clip (a
    // skeleton's Toe0 lies below Foot, so at one sample it collapsed under 0.05 and the
    // extent fallback printed one huge print beside three small ones). One foot length per
    // clip, the median of its contacts, keeps every print of one figure the same size and
    // the approved size (the typical contact). The rig without a toe bone has sole 0 at
    // every sample, so its fallback is the same everywhere.
    let mut raw = Vec::new();
    for (index, limb) in limbs.iter().enumerate().take(if paws { 4 } else { 2 }) {
        let left = matches!(index, 0 | 2);
        for (phase, (heel, toe), lift) in treads(limb, reach) {
            if lift <= CONTACT_LIFT {
                continue;
            }
            let sole = (toe[0] - heel[0]).hypot(toe[1] - heel[1]);
            let foot = if !paws {
                if sole > 0.05 {
                    (sole * 1.05).clamp(0.14, 0.9)
                } else {
                    (extent * 0.13).clamp(0.14, 0.9)
                }
            } else {
                (extent * 0.07).clamp(0.07, 0.4)
            };
            raw.push((
                phase,
                [(heel[0] + toe[0]) * 0.5, (heel[1] + toe[1]) * 0.5],
                foot,
                left,
            ));
        }
    }
    if raw.is_empty() {
        return Vec::new();
    }
    let mut lengths: Vec<f32> = raw.iter().map(|(_, _, foot, _)| *foot).collect();
    lengths.sort_by(f32::total_cmp);
    let half_median = lengths.len() / 2;
    let foot = lengths.get(half_median).map_or(0.0, |&high| {
        if lengths.len() % 2 == 1 {
            high
        } else {
            let low = lengths
                .get(half_median.wrapping_sub(1))
                .copied()
                .unwrap_or(high);
            (low + high) * 0.5
        }
    });
    // The shape carries its own length:width; the cloven hoof derives its length from the
    // approved width instead of the foot's length.
    let width_ratio = if paws { 0.9 } else { 0.46 };
    let half = shape.stamp_half(foot, width_ratio);
    let mut out: Vec<Contact> = raw
        .into_iter()
        .map(|(phase, at, _, left)| Contact {
            phase,
            at,
            half,
            left,
        })
        .collect();
    out.sort_by(|a, b| a.phase.total_cmp(&b.phase));
    out
}

/// Where a limb is: its heel and its toe.
type Sole = ([f32; 3], [f32; 3]);

/// A limb over the clip: its heel and toe at each sample, `None` where the rig has no such bone.
type Limb = Vec<Option<Sole>>;

/// Every stretch of the clip in which a limb stands: for each the middle's share of the clip, its
/// heel and toe then, and how far it lifts otherwise. A clip that holds more than one stride has a
/// stretch per stride, so every step is given; empty when the limb never comes within `reach`.
fn treads(limb: &Limb, reach: f32) -> Vec<(f32, Sole, f32)> {
    let low = |(heel, toe): Sole| heel[2].min(toe[2]);
    let Some(heights) = limb
        .iter()
        .map(|p| p.map(low))
        .collect::<Option<Vec<f32>>>()
    else {
        return Vec::new();
    };
    let Some((floor, top)) = heights
        .iter()
        .copied()
        .fold(None, |acc: Option<(f32, f32)>, h| match acc {
            Some((lo, hi)) => Some((lo.min(h), hi.max(h))),
            None => Some((h, h)),
        })
    else {
        return Vec::new();
    };
    if !(floor.is_finite() && floor <= reach) {
        return Vec::new();
    }
    let lift = top - floor;
    let n = heights.len();
    let down = |i: usize| {
        heights
            .get(i % n)
            .is_some_and(|h| *h <= floor + lift * 0.12)
    };
    // Every run of low samples, around the clip's end too; a limb down throughout is one stretch.
    let mut starts: Vec<usize> = (0..n)
        .filter(|i| down(*i) && !down((i + n - 1) % n))
        .collect();
    if starts.is_empty() {
        if down(0) {
            starts.push(0);
        } else {
            return Vec::new();
        }
    }
    let mut out: Vec<(f32, Sole, f32)> = Vec::new();
    for start in starts {
        let run = (0..n).take_while(|k| down(start + k)).count().max(1);
        let middle = (start + run / 2) % n;
        if let Some(place) = limb.get(middle).copied().flatten() {
            out.push((middle as f32 / n as f32, place, lift));
        }
    }
    out
}

/// How many times the walk passed `phase` while it went from `from` to `to`, both in clips walked;
/// at most one, and none when the count went back (a new walk) or jumped.
pub fn passed(phase: f32, from: f32, to: f32) -> bool {
    let step = to - from;
    step > 0.0 && step <= 1.0 && (to - phase).floor() > (from - phase).floor()
}

/// A number of our own for a mark's look and scatter, 0..=255: from the figure and the moment,
/// never the sim's random numbers.
pub fn own_seed(a: u32, b: u32) -> u8 {
    let mut h = a
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(b.wrapping_mul(0x85EB_CA77))
        ^ 0x5F0C_4E2D;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h >> 8) as u8
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::foot_shapes::FootShape;

    fn print(at: [f32; 2], born: f32) -> Mark {
        Mark {
            shape: Shape::Foot,
            at,
            heading: 0.7,
            half: [0.08, 0.17],
            soil: Some(Soil::Snow),
            red: false,
            seed: 3,
            strength: 1.0,
            born,
            life: 90.0,
            stamp: 0,
        }
    }

    fn frame(now: f32, fresh: Vec<Laid>) -> MarkFrame {
        MarkFrame {
            now,
            fresh,
            ..MarkFrame::default()
        }
    }

    #[test]
    fn only_snow_sand_and_mud_take_prints() {
        let of = |soil: Soil| -> Vec<u8> {
            (0..=u8::MAX)
                .filter(|n| Soil::of_ground(Ground::of_landscape(*n)) == Some(soil))
                .collect()
        };
        assert_eq!(of(Soil::Snow), [19, 20, 21, 94, 95, 96, 97, 98, 113, 115]);
        assert_eq!(of(Soil::Sand), [49, 58, 63, 64]);
        assert_eq!(of(Soil::Mud), [54, 89, 99]);
    }

    #[test]
    fn a_cell_takes_the_soil_that_is_half_of_it() {
        use crate::terrain_blend::Ground::{Flat, Landscape, LandscapeD, Water};
        let (snow, grass) = (Landscape(19), Landscape(2));
        assert_eq!(soil_of_mix(&[(snow, 0.6), (grass, 0.4)]), Some(Soil::Snow));
        assert_eq!(soil_of_mix(&[(snow, 0.5), (grass, 0.5)]), Some(Soil::Snow));
        assert_eq!(soil_of_mix(&[(snow, 0.3), (grass, 0.7)]), None);
        let three = [(snow, 0.4), (grass, 0.3), (Landscape(16), 0.3)];
        assert_eq!(soil_of_mix(&three), None);
        assert_eq!(soil_of_mix(&[(LandscapeD(58), 1.0)]), Some(Soil::Sand));
        assert_eq!(soil_of_mix(&[(Flat(0), 1.0)]), None);
        assert_eq!(soil_of_mix(&[(Water, 1.0)]), None);
        assert_eq!(soil_of_mix(&[]), None);
    }

    /// Every corner of a laid mark, and the middle of every triangle, lies the lift above the
    /// ground on a rough slope: no triangle of a mark crosses a crease.
    #[test]
    fn a_mark_lies_on_the_grounds_own_triangles() {
        let corner = |x: u16, y: u16| {
            f32::from(x) * 0.8 + f32::from(y) * 0.25 + f32::from((x * 7 + y * 13) % 5) * 0.45
        };
        let ground = |x: f32, z: f32| crate::objects::plane_height_at(48, &corner, x, z);
        for (shape, half) in [
            (Shape::Foot, [0.1, 0.2]),
            (Shape::Pool, [0.9, 0.9]),
            (Shape::Scorch, [MAX_SCORCH_HALF, MAX_SCORCH_HALF]),
        ] {
            for k in 0..60 {
                let mark = Mark {
                    shape,
                    half,
                    heading: k as f32 * 0.37,
                    ..print([30.0 + k as f32 * 0.23, 31.0 + k as f32 * 0.31], 0.0)
                };
                let laid = mark.lay(ground).expect("fits its slot");
                let mut area = 0.0;
                for tri in laid.vertices.as_chunks::<3>().0 {
                    let mid = |i: usize| tri.iter().map(|v| v.position[i]).sum::<f32>() / 3.0;
                    let above = mid(1) - ground(mid(0), mid(2));
                    assert!(
                        (above - crate::objects::DECAL_LIFT).abs() < 2e-3,
                        "{shape:?} {k}: {above}"
                    );
                    let p = |i: usize| (tri[i].position[0], tri[i].position[2]);
                    let ((ax, az), (bx, bz), (cx, cz)) = (p(0), p(1), p(2));
                    area += ((bx - ax) * (cz - az) - (bz - az) * (cx - ax)).abs() * 0.5;
                }
                let whole = 4.0 * half[0] * half[1];
                assert!((area / whole - 1.0).abs() < 0.01, "{shape:?} {k}: {area}");
            }
        }
    }

    #[test]
    fn a_marks_axes_run_across_and_along() {
        let mark = Mark {
            heading: 0.0,
            ..print([10.0, 10.0], 0.0)
        };
        let laid = mark.lay(|_, _| 0.0).unwrap();
        let toe = laid
            .vertices
            .iter()
            .max_by_key(|v| v.local[1])
            .expect("a corner");
        assert!(toe.position[0] > 10.16, "along is the heading: {toe:?}");
    }

    #[test]
    fn a_broken_mark_is_not_made() {
        assert!(print([f32::NAN, 0.0], 0.0).lay(|_, _| 0.0).is_none());
        let flat = Mark {
            half: [0.0, 1.0],
            ..print([5.0, 5.0], 0.0)
        };
        assert!(flat.lay(|_, _| 0.0).is_none());
    }

    #[test]
    fn the_oldest_mark_goes_when_the_ring_is_full() {
        let mut rings = Rings::default();
        let slots = Class::Foot.slots();
        for n in 0..slots + 5 {
            let laid = print([5.0, 5.0], n as f32 * 0.01).lay(|_, _| 0.0).unwrap();
            let mut writes = Vec::new();
            rings.take(
                &frame(n as f32 * 0.01, vec![laid]),
                |_| false,
                |at, v| {
                    writes.push((at, v.len()));
                },
            );
            let slot = Class::Foot.base() + (n % slots) * Class::Foot.slot_vertices();
            assert_eq!(writes, [(slot, Class::Foot.slot_vertices())]);
        }
        assert_eq!(rings.counts(), [0, 0, slots as u32]);
        let ranges = rings.ranges();
        assert_eq!(ranges.len(), 2, "the ring wraps");
        let drawn: u32 = ranges.iter().map(|r| r.end - r.start).sum();
        assert_eq!(drawn as usize, slots * Class::Foot.slot_vertices());
        assert!(ranges.iter().all(|r| r.end as usize <= TOTAL_VERTICES));
        let [lo, hi] = rings.crowding(Class::Foot);
        assert!(lo >= 0.0 && hi > lo, "the oldest fade: {lo} {hi}");
    }

    #[test]
    fn a_ring_with_room_fades_nothing_early() {
        let mut rings = Rings::default();
        let laid = print([5.0, 5.0], 0.0).lay(|_, _| 0.0).unwrap();
        rings.take(&frame(0.0, vec![laid]), |_| false, |_, _| {});
        assert!(rings.crowding(Class::Foot)[1] < 0.0);
    }

    #[test]
    fn marks_end_with_their_life_and_with_the_ground_under_them() {
        let mut rings = Rings::default();
        let lay = |x: f32| print([x, 5.0], 0.0).lay(|_, _| 0.0).unwrap();
        rings.take(&frame(0.0, vec![lay(5.0), lay(50.0)]), |_| false, |_, _| {});
        assert_eq!(rings.counts()[2], 2);
        let moved = MarkFrame {
            cleared: vec![[0.0, 0.0, 10.0, 10.0]],
            ..frame(1.0, Vec::new())
        };
        let mut blanked = 0;
        rings.take(
            &moved,
            |_| false,
            |_, v| {
                blanked += 1;
                assert!(v.iter().all(|v| *v == MarkVertex::default()));
            },
        );
        assert_eq!((rings.counts()[2], blanked), (1, 1));
        rings.take(&frame(91.0, Vec::new()), |_| false, |_, _| {});
        assert_eq!(rings.counts()[2], 0);
        assert!(rings.ranges().is_empty(), "nothing is drawn");
    }

    #[test]
    fn other_ground_takes_prints_only_under_snow() {
        let laid = Mark {
            soil: None,
            ..print([5.0, 5.0], 0.0)
        }
        .lay(|_, _| 0.0)
        .unwrap();
        assert!(laid.needs_snow);
        let mut rings = Rings::default();
        rings.take(&frame(0.0, vec![laid.clone()]), |_| false, |_, _| {});
        assert_eq!(rings.counts()[2], 0);
        rings.take(&frame(0.0, vec![laid]), |_| true, |_, _| {});
        assert_eq!(rings.counts()[2], 1);
    }

    #[test]
    fn a_phase_is_passed_once_a_clip() {
        assert!(passed(0.25, 0.2, 0.3));
        assert!(!passed(0.25, 0.3, 0.4));
        assert!(passed(0.25, 0.9, 1.3), "over the clip's end");
        assert!(!passed(0.25, 3.2, 0.3), "a new walk");
        assert!(!passed(0.25, 0.0, 7.0), "a jump");
    }

    /// A foot that is low for a third of the clip stands in the middle of that third, also when
    /// the stretch runs over the clip's end.
    #[test]
    fn a_foot_stands_in_the_middle_of_its_low_stretch() {
        let limb: Limb = (0..24)
            .map(|i| {
                let z = if (i + 4) % 24 < 8 { 0.05 } else { 0.3 };
                Some(([0.1, 0.0, z], [0.1, -0.2, z]))
            })
            .collect();
        let found = treads(&limb, 0.24);
        assert_eq!(found.len(), 1);
        let (phase, _, lift) = found[0];
        assert!(phase < 1e-6, "{phase}");
        assert!((lift - 0.25).abs() < 1e-6);
        let high: Limb = limb
            .iter()
            .map(|p| p.map(|(h, t)| ([h[0], h[1], h[2] + 2.0], [t[0], t[1], t[2] + 2.0])))
            .collect();
        assert!(treads(&high, 0.24).is_empty(), "a flyer's feet");
    }

    /// A walk or run clip can hold more than one stride: each low stretch of each foot is a
    /// contact, not only the longest one (traces204's hero Run clip: two footfalls per foot).
    #[test]
    fn every_stride_of_a_clip_is_a_contact() {
        let limb: Limb = (0..24)
            .map(|i| {
                let down = (4..=5).contains(&i) || (16..=17).contains(&i);
                let z = if down { 0.0 } else { 0.3 };
                Some(([0.1, 0.0, z], [0.1, -0.2, z]))
            })
            .collect();
        let found = treads(&limb, 0.24);
        let phases: Vec<f32> = found.iter().map(|(phase, _, _)| *phase).collect();
        assert_eq!(phases.len(), 2, "{phases:?}");
        assert!((phases[0] - 5.0 / 24.0).abs() < 1e-6, "{phases:?}");
        assert!((phases[1] - 17.0 / 24.0).abs() < 1e-6, "{phases:?}");
    }

    #[test]
    fn the_memory_is_bounded() {
        assert_eq!(std::mem::size_of::<MarkVertex>(), 36);
        const { assert!(BUFFER_BYTES < 5 * 1024 * 1024) };
        // The foot shapes: 14 layers of 128 x 128 texels (224 KB), made with the pass.
        const {
            assert!(
                crate::foot_shapes::SHAPE_LAYERS
                    * crate::foot_shapes::SHAPE_SIZE
                    * crate::foot_shapes::SHAPE_SIZE
                    <= 256 * 1024
            )
        };
    }

    /// A footprint carries its shape's layer (plus one) into its vertices; the other marks keep
    /// the foot field 0 whatever they are given.
    #[test]
    fn a_print_carries_its_shape_layer_into_its_vertices() {
        let layer = FootShape::Bare3.layer(true) + 1;
        let laid = Mark {
            stamp: layer,
            ..print([5.0, 5.0], 0.0)
        }
        .lay(|_, _| 0.0)
        .unwrap();
        assert!(laid.vertices.iter().all(|v| v.foot == layer));
        let scorch = Mark {
            shape: Shape::Pool,
            stamp: 7,
            ..print([5.0, 5.0], 0.0)
        };
        let laid = scorch.lay(|_, _| 0.0).unwrap();
        assert!(laid.vertices.iter().all(|v| v.foot == 0));
    }

    /// A model of a unit from the install (the corpus); `None` without one.
    fn corpus_model(unit: u16) -> Option<FigureModel> {
        let install = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)?;
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
        let art = crate::Art::open(&install, &db).ok()?;
        let recipe = art.dress(
            &sf_game::Figure {
                unit_id: unit,
                ..Default::default()
            },
            crate::HeroLook::default(),
        )?;
        FigureModel::load(&art, &recipe).ok()
    }

    /// A smooth HD model's walk clip uses the same skeleton bones and gives the same foot
    /// contacts as the shipped mesh (TRACES-01-10): the contacts read the limbs from the walk
    /// clips, not from the refined surface geometry. Five figures, all five footprint shapes.
    #[test]
    fn a_smooth_hd_figure_gives_the_same_contacts_as_the_shipped_mesh() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        else {
            println!("skip: no install");
            return;
        };
        let db = match sf_data::Database::load(&install.join("data").join("GameData.cff")) {
            Ok(db) => db,
            Err(_) => {
                println!("skip: no game database");
                return;
            }
        };
        let art = match crate::Art::open(&install, &db) {
            Ok(art) => art,
            Err(_) => {
                println!("skip: cannot open art");
                return;
            }
        };
        let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
            println!("skip: no curated game folder");
            return;
        };
        let _switches = crate::hd_models::SWITCHES
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::hd_models::set_gamedata_dir(gamedata);
        let cat = sf_game::UnitCatalog::from_database(&db);
        let book = crate::foot_shapes::ShapeBook::from_catalog(&cat);
        let cases = [
            (605u16, FootShape::Bony),
            (475, FootShape::Boot),
            (783, FootShape::Bare3),
            (190, FootShape::Bare5),
            (269, FootShape::ClovenHoof),
        ];
        for (unit, shape) in cases {
            let race = cat.unit(unit).map(|u| u.race).unwrap_or(255);
            assert_eq!(
                book.shape_of(unit, race),
                Some(shape),
                "unit {unit} race {race} shape"
            );
            let recipe = art
                .dress(
                    &sf_game::Figure {
                        unit_id: unit,
                        ..Default::default()
                    },
                    crate::HeroLook::default(),
                )
                .unwrap_or_else(|| panic!("unit {unit}: no recipe"));
            crate::hd_models::set_hd_models(false);
            let shipped = FigureModel::load(&art, &recipe)
                .unwrap_or_else(|e| panic!("unit {unit}: shipped model: {e}"));
            crate::hd_models::set_hd_models(true);
            let smooth = FigureModel::load(&art, &recipe)
                .unwrap_or_else(|e| panic!("unit {unit}: smooth HD model: {e}"));
            crate::hd_models::set_hd_models(false);
            assert!(
                smooth.mesh.vertices.len() > shipped.mesh.vertices.len(),
                "unit {unit}: the smooth HD mesh did not load ({} vs {} vertices)",
                smooth.mesh.vertices.len(),
                shipped.mesh.vertices.len()
            );
            let shipped_contacts = contacts(&shipped, ClipKind::Walk, shipped.height(), shape);
            let smooth_contacts = contacts(&smooth, ClipKind::Walk, smooth.height(), shape);
            assert!(
                !shipped_contacts.is_empty(),
                "unit {unit}: the shipped walk has no contacts"
            );
            assert_eq!(
                shipped_contacts.len(),
                smooth_contacts.len(),
                "unit {unit}: contact count"
            );
            for (a, b) in shipped_contacts.iter().zip(&smooth_contacts) {
                assert_eq!(a.left, b.left, "unit {unit}: side");
                assert!(
                    (a.phase - b.phase).abs() < 1e-5
                        && (a.at[0] - b.at[0]).abs() < 1e-5
                        && (a.at[1] - b.at[1]).abs() < 1e-5
                        && (a.half[0] - b.half[0]).abs() < 1e-5
                        && (a.half[1] - b.half[1]).abs() < 1e-5,
                    "unit {unit}: shipped {a:?} smooth {b:?}"
                );
            }
        }
    }

    /// The approved sizes stay: two legs give the narrow boot-like oval, four legs the wide paw,
    /// and each contact knows its side.
    #[test]
    fn a_walk_keeps_the_approved_sizes_and_both_sides() {
        let (Some(goblin), Some(wolf)) = (corpus_model(783), corpus_model(349)) else {
            println!("skip: no install");
            return;
        };
        let gob = contacts(&goblin, ClipKind::Walk, goblin.height(), FootShape::Bare3);
        assert!(!gob.is_empty(), "a goblin walks");
        assert!(
            gob.iter().any(|c| c.left) && gob.iter().any(|c| !c.left),
            "both sides"
        );
        for c in &gob {
            assert!((c.half[0] - c.half[1] * 0.46).abs() < 1e-5, "{c:?}");
            assert!((0.14..=0.9).contains(&c.half[1]), "{c:?}");
        }
        let paw = contacts(&wolf, ClipKind::Walk, wolf.height(), FootShape::Paw);
        assert!(!paw.is_empty(), "a wolf walks");
        assert!(
            paw.iter().any(|c| c.left) && paw.iter().any(|c| !c.left),
            "both sides"
        );
        for c in &paw {
            assert!((c.half[0] - c.half[1] * 0.9).abs() < 1e-5, "{c:?}");
            assert!((0.07..=0.4).contains(&c.half[1]), "{c:?}");
        }
    }

    /// Every contact of one figure gets the same size, in both clips: the foot's length is
    /// the 3-D bone distance (a skeleton's Toe0 is below Foot, so the old 2-D projection
    /// collapsed at one sample and the width-fallback printed one print twice as long as the
    /// others). The cloven hoof's stamp is square: its length comes from the approved width.
    #[test]
    fn a_figure_prints_one_size_for_all_its_contacts() {
        for (unit, shape) in [
            (605u16, FootShape::Bony),
            (475, FootShape::Boot),
            (783, FootShape::Bare3),
            (190, FootShape::Bare5),
            (269, FootShape::ClovenHoof),
        ] {
            let Some(model) = corpus_model(unit) else {
                println!("skip: no install");
                return;
            };
            for kind in [ClipKind::Walk, ClipKind::Run] {
                let cs = contacts(&model, kind, model.height(), shape);
                if cs.is_empty() {
                    continue;
                }
                let first = cs[0].half;
                for c in &cs {
                    assert!(
                        (c.half[0] - first[0]).abs() < 1e-5 && (c.half[1] - first[1]).abs() < 1e-5,
                        "unit {unit} {kind:?}: {c:?} beside {first:?}"
                    );
                }
                if shape == FootShape::ClovenHoof {
                    for c in &cs {
                        assert!(
                            (c.half[0] - c.half[1]).abs() < 1e-5,
                            "unit {unit} {kind:?}: square hoof stamp {c:?}"
                        );
                    }
                }
            }
        }
        // The skeleton's prints are all the minimum boot-like size, none the old fallback.
        let Some(skeleton) = corpus_model(605) else {
            println!("skip: no install");
            return;
        };
        let cs = contacts(&skeleton, ClipKind::Run, skeleton.height(), FootShape::Bony);
        assert!(!cs.is_empty());
        for c in &cs {
            assert!((c.half[1] - 0.14).abs() < 1e-3, "skeleton {c:?}");
        }
    }

    /// The cloven hoof's painted picture is at most 1.25 : 1 long:wide; paw and claw keep
    /// their approved stretch (their painted aspect times their own stamp ratio), not a hoof's.
    #[test]
    fn the_hoof_is_near_square_and_paw_and_claw_are_not_stretched_like_it() {
        fn ink_aspect(shape: FootShape) -> f32 {
            let pixels = FootShape::layer_pixels(shape.layer(true)).expect("picture");
            let n = crate::foot_shapes::SHAPE_SIZE as usize;
            let (mut x0, mut x1, mut y0, mut y1) = (n, 0usize, n, 0usize);
            for (row, line) in pixels.chunks_exact(n).enumerate() {
                for (col, v) in line.iter().enumerate() {
                    if *v > 20 {
                        x0 = x0.min(col);
                        x1 = x1.max(col);
                        y0 = y0.min(row);
                        y1 = y1.max(row);
                    }
                }
            }
            (y1 - y0 + 1) as f32 / (x1 - x0 + 1) as f32
        }
        let hoof = ink_aspect(FootShape::ClovenHoof);
        assert!(hoof <= 1.25, "hoof picture aspect {hoof}");
        assert!((hoof * FootShape::ClovenHoof.stamp_length_width() - hoof).abs() < 1e-5);
        for (shape, limit) in [
            (FootShape::Paw, 1.5f32),
            (FootShape::Claw, 2.0f32),
            (FootShape::Boot, 4.5),
            (FootShape::Bare3, 3.2),
        ] {
            let printed = ink_aspect(shape) * shape.stamp_length_width();
            assert!(printed <= limit, "{shape:?} printed aspect {printed}");
            assert!(printed >= 1.0, "{shape:?} printed aspect {printed}");
        }
        // Same stamp ratio for a claw on two or four legs, paw the same.
        assert_eq!(
            FootShape::Claw.stamp_length_width(),
            FootShape::Paw.stamp_length_width()
        );
        assert!(FootShape::Claw.stamp_length_width() > 1.0);
        assert!(FootShape::ClovenHoof.stamp_length_width() == 1.0);
    }

    #[test]
    fn the_ground_print_strength_is_one_factor_per_soil() {
        assert!((Soil::Snow.footprint_strength() - 1.3).abs() < 1e-6);
        assert!((Soil::Sand.footprint_strength() - 2.5).abs() < 1e-6);
        assert!((Soil::Mud.footprint_strength() - 1.0).abs() < 1e-6);
        let laid = Mark {
            strength: 2.0,
            ..print([5.0, 5.0], 0.0)
        }
        .lay(|_, _| 0.0)
        .unwrap();
        assert_eq!(laid.vertices[0].look[3], (2.0 * STRENGTH_UNIT) as u8);
        let one = Mark {
            strength: 1.0,
            ..print([5.0, 5.0], 0.0)
        }
        .lay(|_, _| 0.0)
        .unwrap();
        assert_eq!(one.vertices[0].look[3], STRENGTH_UNIT as u8);
    }

    /// The direction proof (lead 2026-12-27): every layer's toes lie at positive "along" of
    /// `Mark::lay` and the left print's big-toe side lies on the right of travel. Which end is
    /// the toes and which side has the big toe are computed from the embedded picture (separate
    /// toe marks / wider ball in each half, ink mass in the toe band), never from a flag.
    #[test]
    fn every_layers_toes_point_along_the_heading_and_the_left_inner_side_is_right_of_travel() {
        // The shader reads the picture through the same formula as `stamp_uv`.
        assert!(
            MARKS_WGSL.contains("let uv = vec2<f32>(0.5 - 0.5 * p.x, 0.5 - 0.5 * p.y);"),
            "the shader's stamp mapping changed"
        );
        let n = crate::foot_shapes::SHAPE_SIZE as usize;
        // Per-half feature: the most separate runs across any row, then the widest row.
        fn half_feature(pixels: &[u8], rows: std::ops::Range<usize>) -> (usize, usize) {
            let n = crate::foot_shapes::SHAPE_SIZE as usize;
            let (mut max_runs, mut max_width) = (0usize, 0usize);
            for row in rows {
                let line = &pixels[row * n..(row + 1) * n];
                let mut runs = 0usize;
                let mut width = 0usize;
                let mut first = None;
                let mut last = 0usize;
                let mut was = false;
                for (col, v) in line.iter().enumerate() {
                    let ink = *v > 20;
                    if ink {
                        first.get_or_insert(col);
                        last = col;
                        if !was {
                            runs += 1;
                        }
                    }
                    was = ink;
                }
                if first.is_some() {
                    width = last - first.unwrap_or(0) + 1;
                }
                max_runs = max_runs.max(runs);
                max_width = max_width.max(width);
            }
            (max_runs, max_width)
        }
        // The world point of a laid mark at the mark-local point `p`, read off the vertices
        // `Mark::lay` made.
        fn laid_world(laid: &Laid, p: [f32; 2]) -> Option<[f32; 2]> {
            for tri in laid.vertices.as_chunks::<3>().0 {
                let q = tri.map(|v| {
                    [
                        f32::from(v.local[0]) / 32_767.0,
                        f32::from(v.local[1]) / 32_767.0,
                    ]
                });
                // Barycentric coordinates of p in the triangle.
                let det = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1])
                    - (q[2][0] - q[0][0]) * (q[1][1] - q[0][1]);
                if det.abs() < 1e-9 {
                    continue;
                }
                let a = ((p[0] - q[0][0]) * (q[2][1] - q[0][1])
                    - (q[2][0] - q[0][0]) * (p[1] - q[0][1]))
                    / det;
                let b = ((q[1][0] - q[0][0]) * (p[1] - q[0][1])
                    - (p[0] - q[0][0]) * (q[1][1] - q[0][1]))
                    / det;
                let c = 1.0 - a - b;
                if a >= -1e-3 && b >= -1e-3 && c >= -1e-3 {
                    return Some([
                        c * tri[0].position[0] + a * tri[1].position[0] + b * tri[2].position[0],
                        c * tri[0].position[2] + a * tri[1].position[2] + b * tri[2].position[2],
                    ]);
                }
            }
            None
        }
        let heading = 0.7f32;
        let forward = [heading.cos(), heading.sin()];
        // Right of travel in renderer (x, z): heading + 90 degrees.
        let right = [-heading.sin(), heading.cos()];
        for shape in crate::foot_shapes::SHAPES {
            for left in [true, false] {
                let layer = shape.layer(left);
                let pixels = FootShape::layer_pixels(layer).expect("layer decodes");
                assert_eq!(pixels.len(), n * n);
                let top = half_feature(&pixels, 0..n / 2);
                let bottom = half_feature(&pixels, n / 2..n);
                let toes_on_top = top > bottom;
                assert_ne!(
                    top,
                    bottom,
                    "{shape:?} {}: neither half is the toe side",
                    if left { "L" } else { "R" }
                );
                let mark = Mark {
                    shape: Shape::Foot,
                    at: [12.0, -7.0],
                    heading,
                    half: [0.3, 0.6],
                    soil: Some(Soil::Snow),
                    red: false,
                    seed: 1,
                    strength: 1.0,
                    born: 0.0,
                    life: 90.0,
                    stamp: layer + 1,
                };
                let laid = mark.lay(|_, _| 0.0).expect("lays");
                assert!(laid.vertices.iter().all(|v| v.foot == layer + 1));
                let along = |world: [f32; 2]| {
                    (world[0] - mark.at[0]) * forward[0] + (world[1] - mark.at[1]) * forward[1]
                };
                let rightward = |world: [f32; 2]| {
                    (world[0] - mark.at[0]) * right[0] + (world[1] - mark.at[1]) * right[1]
                };
                // Centroids (ink mass) of the two halves in picture coordinates.
                let mut sums = [(0.0f32, 0.0f32, 0.0f32); 2];
                let mut side_mass = [0.0f32; 2];
                let mut side_u = [0.0f32; 2];
                let toe_rows = if toes_on_top { 0..n / 2 } else { n / 2..n };
                for row in 0..n {
                    let half = usize::from(row >= n / 2);
                    let in_toes = toe_rows.contains(&row);
                    for col in 0..n {
                        let v = f32::from(pixels[row * n + col]);
                        if v <= 20.0 {
                            continue;
                        }
                        let u = (col as f32 + 0.5) / n as f32;
                        let w = (row as f32 + 0.5) / n as f32;
                        sums[half].0 += u * v;
                        sums[half].1 += w * v;
                        sums[half].2 += v;
                        if in_toes {
                            let side = usize::from(col >= n / 2);
                            side_mass[side] += v;
                            side_u[side] += u * v;
                        }
                    }
                }
                let centroid = |half: usize| {
                    let (su, sw, total) = sums[half];
                    [su / total, sw / total]
                };
                let toe_half = usize::from(!toes_on_top);
                let heel_half = 1 - toe_half;
                let toe_uv = centroid(toe_half);
                let heel_uv = centroid(heel_half);
                let toe_world = laid_world(&laid, stamp_p(toe_uv)).expect("toe in quad");
                let heel_world = laid_world(&laid, stamp_p(heel_uv)).expect("heel in quad");
                assert!(
                    along(toe_world) > 0.05,
                    "{shape:?} {}: toes lie at along {} (heading {heading})",
                    if left { "L" } else { "R" },
                    along(toe_world)
                );
                assert!(
                    along(heel_world) < -0.05,
                    "{shape:?} {}: heel lies at along {}",
                    if left { "L" } else { "R" },
                    along(heel_world)
                );
                // The left/right big-toe side, from the ink mass of the toe band.
                let total = side_mass[0] + side_mass[1];
                if (side_mass[0] - side_mass[1]).abs() > 0.001 * total {
                    let right_picture = side_mass[1] > side_mass[0];
                    // A left foot's inner side is the picture's right (big toe); a right
                    // foot's is the picture's left (the mirrored picture).
                    assert_eq!(
                        right_picture,
                        left,
                        "{shape:?} {}: inner side is not where its foot picture puts it",
                        if left { "L" } else { "R" }
                    );
                    // Map the inner side's ink centroid in the toe band; it must lie on the
                    // right of travel for the left foot and the left for the right foot.
                    let side = usize::from(right_picture);
                    let inner_uv = [side_u[side] / side_mass[side], toe_uv[1]];
                    let inner_world =
                        laid_world(&laid, stamp_p(inner_uv)).expect("inner side in quad");
                    let across = rightward(inner_world);
                    if left {
                        assert!(across > 0.0, "{shape:?} L: inner side across {across}");
                    } else {
                        assert!(across < 0.0, "{shape:?} R: inner side across {across}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_shader_validates_and_its_frame_is_the_shared_ones_prefix() {
        let module = naga::front::wgsl::parse_str(MARKS_WGSL).expect("parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("validates");
        let own = crate::shafts::tests::frame_rows(MARKS_WGSL);
        let main = crate::shafts::tests::frame_rows(crate::shaders::COMMON_WGSL);
        assert_eq!(own, main[..own.len()]);
    }
}
