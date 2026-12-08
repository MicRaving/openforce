// SPDX-License-Identifier: GPL-3.0-or-later
//! Ambient particles riding the one wind (RENDER-04, ours - V-07): sparse drifting leaves near
//! the trees that sway, dust motes over open ground and embers over a fire or a burning building.
//!
//! * **One wind.** Every particle is advected by the frame's own wind row (`frame.wind`, the
//!   director's resolved wind, RENDER-03-18) and sampled in the same gust field the crowns read
//!   (`wind_gust_at` + `wind_gust.x`, RENDER-04 section 2), read upwind by the carried distance
//!   (`frame.drift x cloud size`) exactly as the foliage does, so a gust crest reaches a leaf when
//!   it reaches the tree. Nothing here owns a direction or a speed.
//! * **Where they come from.** The trees are the scene's own swaying plants (the same
//!   `scene::foliage_sway` rule the crowns take), the embers rise where the engine's effect lights
//!   burn (a building's flame, a lamp - `effects.lights()`), and dust belongs to no emitter: it
//!   floats in a volume around the eye. A CPU pass picks the nearest emitters once every half
//!   second of the run's own clock and hands them to the shader in [`MAX_SOURCES`] rows.
//! * **Cost and determinism.** A slot's position is a pure function of `(slot, the clock, the
//!   frame's wind)` - the shader integrates nothing, as the rain and the snow do (RENDER-09) - so
//!   a pinned capture shows one moment and `--twice` reproduces it byte for byte. A slot is one
//!   billboard; the level caps how many live ([`LOW_SLOTS`] / [`HIGH_SLOTS`]) and Off draws
//!   nothing at all.
//!
//! The effect is ours (a modernisation, `docs/PLAN.md` D19, owner-approved 2026-12-06) and a
//! setting, off by default, so every original-look capture stays as it was.

use crate::math::Mat4;
use crate::scene::{NodeKind, Scene};

/// The most emitters one frame hands the shader (trees then fires, nearest first).
pub const MAX_SOURCES: usize = 32;
/// The most trees among [`MAX_SOURCES`]; the rest of the rows are the fires.
pub const MAX_TREES: usize = 24;
/// How far from the eye, renderer metres, an emitter is gathered.
pub const REACH: f32 = 60.0;
/// The level's live slots: Low and High (Off draws nothing).
pub const LOW_SLOTS: u32 = 384;
pub const HIGH_SLOTS: u32 = 1024;
/// How often, seconds of the run's clock, the emitter list is gathered again.
pub const GATHER_SECONDS: f64 = 0.5;

/// How many slots a level draws: 0 Off, [`LOW_SLOTS`] Low, [`HIGH_SLOTS`] High.
pub fn slots_for(level: crate::quality::Ambient) -> u32 {
    match level {
        crate::quality::Ambient::Off => 0,
        crate::quality::Ambient::Low => LOW_SLOTS,
        crate::quality::Ambient::High => HIGH_SLOTS,
    }
}

/// Whether a plant's mesh gives leaves: the swaying plants' rule (`scene::foliage_sway`) narrowed
/// to the woody ones, since a grass blade or a reed has no leaf to shed.
pub fn leaf_source(mesh: Option<&str>, texture: Option<&str>) -> bool {
    if crate::scene::foliage_sway(mesh, texture) <= 0.0 {
        return false;
    }
    let woody = ["tree", "bush", "hedge", "leaf", "vine", "shrub", "crown"];
    [mesh.unwrap_or(""), texture.unwrap_or("")].iter().any(|n| {
        let n = n.to_ascii_lowercase();
        woody.iter().any(|w| n.contains(w))
    })
}

/// The emitters near `eye`: the swaying plants' own crowns, then the engine's effect lights, each
/// nearest first, trees before fires so the shader's row `0..trees` is the leaves' index space.
/// A row is `(x, y, z, kind)`, the crown's height taken above the plant's placed base.
pub fn gather(
    scene: &Scene,
    lights: impl Iterator<Item = [f32; 3]>,
    eye: [f32; 3],
    reach: f32,
) -> Vec<[f32; 4]> {
    let mut trees: Vec<(f32, [f32; 3])> = Vec::new();
    let reach2 = reach * reach;
    for (i, node) in scene.nodes.iter().enumerate() {
        if node.kind != NodeKind::Object || scene.hidden.get(i).copied().unwrap_or(false) {
            continue;
        }
        let Some(mesh) = scene.meshes.get(node.mesh) else {
            continue;
        };
        // The plant is named by its materials, not by the mesh: a placed object's mesh carries
        // its placement's label (the bark and the leaves are two materials with the tree's
        // texture name, and only theirs sway - `Material::classify`, RENDER-01-27). A bare tree
        // (`Leafless`) sways but sheds nothing.
        if !mesh.submeshes.iter().any(|sub| {
            scene.materials.get(sub.material).is_some_and(|m| {
                m.sway > 0.0
                    && m.swing != crate::environment::SwingKind::Leafless
                    && leaf_source(m.name.as_deref(), None)
            })
        }) {
            continue;
        }
        let t = node.transform;
        let Some([x, y, z]) = translation(&t) else {
            continue;
        };
        let d2 =
            (x - eye[0]) * (x - eye[0]) + (y - eye[1]) * (y - eye[1]) + (z - eye[2]) * (z - eye[2]);
        if !d2.is_finite() || d2 > reach2 {
            continue;
        }
        // The crown stands about three renderer units above the plant's own base (the trunk's
        // fork on the shipped trees); a bush's leaves are lower and closer, so the leaf's own
        // spawn spread (the shader's) covers the difference.
        trees.push((d2, [x, y + 3.0, z]));
    }
    trees.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1[0].total_cmp(&b.1[0])));
    trees.truncate(MAX_TREES);

    let mut fires: Vec<(f32, [f32; 3])> = Vec::new();
    for pos in lights {
        let d2 = (pos[0] - eye[0]) * (pos[0] - eye[0])
            + (pos[1] - eye[1]) * (pos[1] - eye[1])
            + (pos[2] - eye[2]) * (pos[2] - eye[2]);
        if !d2.is_finite() || d2 > reach2 {
            continue;
        }
        fires.push((d2, pos));
    }
    fires.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1[0].total_cmp(&b.1[0])));
    fires.truncate(MAX_SOURCES.saturating_sub(trees.len()));

    trees
        .into_iter()
        .map(|(_, p)| [p[0], p[1], p[2], 1.0])
        .chain(fires.into_iter().map(|(_, p)| [p[0], p[1], p[2], 2.0]))
        .collect()
}

/// A transform's translation, `None` for a non-finite one (the matrix is column-major, the
/// fourth column its origin).
fn translation(m: &Mat4) -> Option<[f32; 3]> {
    let t = [m.0[3][0], m.0[3][1], m.0[3][2]];
    t.iter().all(|v| v.is_finite()).then_some(t)
}

/// How many of a list of sources are trees (they come first).
pub fn trees_of(sources: &[[f32; 4]]) -> u32 {
    u32::try_from(sources.iter().take_while(|s| s[3] < 1.5).count()).unwrap_or(0)
}

/// The pass's GPU side: the pipeline, the sources buffer and the row of counts.
pub struct AmbientGpu {
    pub pipeline: wgpu::RenderPipeline,
    /// The pass's group(1): the emitter rows and their counts.
    pub bind_group: wgpu::BindGroup,
    /// The sources buffer (fixed [`MAX_SOURCES`] rows).
    pub sources: wgpu::Buffer,
    /// The counts row: sources, trees, fires, the level's slots.
    pub row: wgpu::Buffer,
    /// What the last upload held (the gather's cache: the key and its counts row; a change
    /// gathers again).
    pub cache: std::sync::Mutex<Option<(Gather, [u32; 4])>>,
}

/// What the last gather was made for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gather {
    /// The run's clock, quantised to [`GATHER_SECONDS`].
    pub seconds: i64,
    /// The scene's node count (a new or retired node gathers again).
    pub nodes: usize,
    /// The eye's own metre cell.
    pub eye: [i32; 3],
}

impl Gather {
    /// The key a frame's gather would have.
    pub fn of(seconds: f64, nodes: usize, eye: [f32; 3]) -> Option<Gather> {
        if !seconds.is_finite() || !eye.iter().all(|v| v.is_finite()) {
            return None;
        }
        Some(Gather {
            seconds: (seconds / GATHER_SECONDS).floor() as i64,
            nodes,
            eye: eye.map(|v| v.round() as i32),
        })
    }
}

impl AmbientGpu {
    pub fn new(
        device: &wgpu::Device,
        frame_bgl: &wgpu::BindGroupLayout,
        target_format: wgpu::TextureFormat,
        samples: u32,
    ) -> crate::error::R<Self> {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render ambient particles"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render ambient layout"),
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
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render ambient pass"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("sf-render ambient pipeline layout"),
                    bind_group_layouts: &[Some(frame_bgl), Some(&bgl)],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_sprite"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_sprite"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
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
            label: Some("sf-render ambient counts"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sources = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render ambient sources"),
            size: (MAX_SOURCES * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render ambient"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: row.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: sources.as_entire_binding(),
                },
            ],
        });
        Ok(AmbientGpu {
            pipeline,
            bind_group,
            sources,
            row,
            cache: std::sync::Mutex::new(None),
        })
    }

    /// Upload the emitter rows for this frame (gathered again only when the [`Gather`] key
    /// changed) and the level's slot count. `fires` are the engine's effect lights.
    pub fn update(
        &self,
        queue: &wgpu::Queue,
        scene: &Scene,
        fires: impl FnOnce() -> Vec<[f32; 3]>,
        eye: [f32; 3],
        seconds: f64,
        level: crate::quality::Ambient,
    ) -> u32 {
        let slots = slots_for(level);
        if slots == 0 {
            *self
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            return 0;
        }
        let key = Gather::of(seconds, scene.nodes.len(), eye);
        let cached = *self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let counts = match (key, cached) {
            (Some(key), Some((was, counts))) if was == key => {
                let mut counts = counts;
                // The level may have changed since the gather: only the slot count moves.
                counts[3] = slots;
                counts
            }
            (Some(key), _) => {
                let sources = gather(scene, fires().into_iter(), eye, REACH);
                let mut rows = [[0.0f32; 4]; MAX_SOURCES];
                for (slot, s) in sources.iter().take(MAX_SOURCES).enumerate() {
                    if let Some(row) = rows.get_mut(slot) {
                        *row = *s;
                    }
                }
                queue.write_buffer(&self.sources, 0, bytemuck::cast_slice(&rows));
                let trees = trees_of(&sources);
                let total = u32::try_from(sources.len()).unwrap_or(0);
                let counts = [total, trees, total.saturating_sub(trees), slots];
                *self
                    .cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((key, counts));
                counts
            }
            (None, _) => {
                // No finite clock or eye: draw nothing this frame rather than at a made-up spot.
                *self
                    .cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                return 0;
            }
        };
        queue.write_buffer(&self.row, 0, bytemuck::cast_slice(&counts));
        crate::gpu::note_gather([counts[0], counts[1], counts[2]]);
        counts[3]
    }
}

/// The pass's whole source: the map's wind field (the shared WGSL the crowns sway with) and the
/// sprite pass.
pub fn source() -> String {
    format!("{}\n{}", crate::shaders::wind_field_wgsl(), AMBIENT_WGSL)
}

/// The particle pass: a procedural billboard per slot, the position a pure function of the slot,
/// the clock and the frame's wind.
pub const AMBIENT_WGSL: &str = r#"
// The prefix of the shared `Frame` (shaders.rs) up to the wind rows: the rows are positional, so
// a field declared out of order reads another.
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
    fog_colour: vec4<f32>,
    fog_a: vec4<f32>,
    fog_b: vec4<f32>,
    sky_sun: vec4<f32>,
    sky_moon: vec4<f32>,
    sun_colour: vec4<f32>,
    sky_misc: vec4<f32>,
    cam_right: vec4<f32>,
    cam_up: vec4<f32>,
    cam_forward: vec4<f32>,
    cloud_sun: vec4<f32>,
    cloud_moon: vec4<f32>,
    drift: vec4<f32>,
    cloud_shadow: vec4<f32>,
    cloud_deck: vec4<f32>,
    wind: vec4<f32>,
    wind_gust: vec4<f32>,
};
@group(0) @binding(0) var<uniform> frame: Frame;

// The emitters: sources (x), trees (y, they come first), fires (z), the level's slots (w).
struct Counts { counts: vec4<u32> };
@group(1) @binding(0) var<uniform> counts: Counts;
// One emitter a row: the place (renderer space) and its kind (1 a tree's crown, 2 a fire).
@group(1) @binding(1) var<storage, read> sources: array<vec4<f32>>;

struct Sprite {
    @builtin(position) clip: vec4<f32>,
    @location(0) colour: vec3<f32>,
    @location(1) alpha: f32,
    // x: 1 a leaf, 2 dust, 3 an ember; y the leaf's tumble phase.
    @location(2) effect: vec2<f32>,
    // The quad's centred corner, -1..1.
    @location(3) corner: vec2<f32>,
};

// A slot's own number, 0..1: the same everywhere, from the slot and a salt only.
fn hash(slot: u32, salt: u32) -> f32 {
    var h = slot * 0x9E3779B1u ^ salt * 0x85EBCA77u;
    h = h ^ (h >> 15u);
    h = h * 0x2545F491u;
    h = h ^ (h >> 13u);
    return f32(h & 0x00FFFFFFu) / 16777215.0;
}

const LEAF_SIZE: f32 = 0.10;
const DUST_SIZE: f32 = 0.045;
const EMBER_SIZE: f32 = 0.045;
// The share of a slot's life a leaf, dust and an ember take, seconds.
const LEAF_LIFE_LO: f32 = 7.0;
const LEAF_LIFE_HI: f32 = 14.0;
const DUST_LIFE_LO: f32 = 5.0;
const DUST_LIFE_HI: f32 = 11.0;
const EMBER_LIFE_LO: f32 = 2.6;
const EMBER_LIFE_HI: f32 = 5.5;
// The share of the wind's speed each kind travels at (ours, by the captures).
const LEAF_CARRY: f32 = 0.75;
const DUST_CARRY: f32 = 0.45;
const EMBER_CARRY: f32 = 0.5;
// The volume dust floats in around the eye, renderer units, and its half height.
const DUST_SIDE: f32 = 18.0;
const DUST_HEIGHT: f32 = 2.6;

fn quad_corner(vertex: u32) -> vec2<f32> {
    let x = select(-1.0, 1.0, vertex == 1u || vertex == 4u || vertex == 5u);
    let y = select(-1.0, 1.0, vertex >= 2u && vertex != 4u);
    return vec2<f32>(x, y);
}

@vertex
fn vs_sprite(@builtin(vertex_index) vertex: u32, @builtin(instance_index) slot: u32) -> Sprite {
    var out: Sprite;
    out.corner = quad_corner(vertex);
    let t = frame.eye.w;
    let trees = counts.counts.y;
    let fires = counts.counts.z;
    let r0 = hash(slot, 1u);
    // The kind: embers where a fire burns (a share of the slots), leaves around the trees that
    // sway, dust in the open air (which is also the whole of a map without either).
    var kind = 2.0;
    if (fires > 0u && r0 < 0.16) {
        kind = 3.0;
    } else if (trees > 0u && r0 < 0.90) {
        kind = 1.0;
    }
    var life = DUST_LIFE_LO + (DUST_LIFE_HI - DUST_LIFE_LO) * hash(slot, 2u);
    if (kind < 1.5) {
        life = LEAF_LIFE_LO + (LEAF_LIFE_HI - LEAF_LIFE_LO) * hash(slot, 2u);
    } else if (kind > 2.5) {
        life = EMBER_LIFE_LO + (EMBER_LIFE_HI - EMBER_LIFE_LO) * hash(slot, 2u);
    }
    let age = fract(t / life + hash(slot, 3u)) * life;
    let speed = max(frame.wind.w, 0.0);
    // The wind's direction and the field, read upwind by the distance the air was carried -
    // the crowns' own rule (RENDER-04 section 9), so a crest reaches the leaf with the tree.
    let carried = frame.drift.xy * max(frame.cloud_deck.y, 1.0);
    var base = vec3<f32>(0.0);
    var size = DUST_SIZE;
    var alpha = 0.10;
    var colour = vec3<f32>(0.55, 0.50, 0.42) * 0.6;
    var carry = DUST_CARRY;
    var rise = 0.0;
    var phase = 0.0;
    if (kind < 1.5) {
        let pick = (slot * 7u) % max(trees, 1u);
        let src = sources[pick].xyz;
        let spread = vec3<f32>(
            (hash(slot, 4u) - 0.5) * 3.4,
            (hash(slot, 5u) - 0.5) * 1.8,
            (hash(slot, 6u) - 0.5) * 3.4,
        );
        base = src + spread;
        size = LEAF_SIZE * (0.7 + 0.6 * hash(slot, 9u));
        alpha = 0.70;
        // A dead leaf's brown, slightly varied, so a swarm does not read as one colour.
        let warm = 0.22 + 0.12 * hash(slot, 10u);
        colour = vec3<f32>(0.26 + warm, 0.14 + warm * 0.6, 0.05 + warm * 0.2);
        carry = LEAF_CARRY;
        phase = age * (2.4 + 3.2 * hash(slot, 11u)) + hash(slot, 8u) * 6.2831853;
        rise = -age * (0.42 + 0.4 * hash(slot, 7u));
    } else if (kind > 2.5) {
        let pick = trees + (slot * 3u) % max(fires, 1u);
        base = sources[pick].xyz + vec3<f32>(
            (hash(slot, 4u) - 0.5) * 0.7,
            (hash(slot, 5u) - 0.5) * 0.4,
            (hash(slot, 6u) - 0.5) * 0.7,
        );
        size = EMBER_SIZE * (0.7 + 0.6 * hash(slot, 9u));
        let flicker = 0.65 + 0.35 * sin(t * 11.0 + hash(slot, 12u) * 25.0);
        alpha = 0.75 * flicker;
        colour = vec3<f32>(2.4, 0.95, 0.24);
        carry = EMBER_CARRY;
        rise = age * (0.5 + 0.55 * hash(slot, 7u));
    } else {
        // Dust: a fixed place in the volume around the eye, so it drifts through the view.
        base = vec3<f32>(
            frame.eye.x + (hash(slot, 4u) * 2.0 - 1.0) * DUST_SIDE,
            frame.eye.y + (hash(slot, 5u) * 2.0 - 1.0) * DUST_HEIGHT,
            frame.eye.z + (hash(slot, 6u) * 2.0 - 1.0) * DUST_SIDE,
        );
        alpha = 0.12 + 0.06 * hash(slot, 13u);
        rise = sin(age * 0.7 + hash(slot, 7u) * 6.2831853) * 0.15;
    }
    let field = 1.0 + (wind_gust_at(base.x - carried.x, base.z - carried.y, t) - 1.0)
        * frame.wind_gust.x;
    let travel = vec2<f32>(frame.wind.x, frame.wind.y) * carry * speed * field * age;
    var centre = base + vec3<f32>(travel.x, rise, travel.y);
    if (kind < 1.5) {
        // A leaf's own spiral as it falls.
        centre = centre + vec3<f32>(cos(phase) * 0.30, 0.0, sin(phase) * 0.30)
            * min(age, 2.5) * 0.4;
    }
    // Fade in from spawn and out at the end of the life, and out with the distance.
    var fade = smoothstep(0.0, 0.7, age) * (1.0 - smoothstep(life - 1.0, life, age));
    let dist = distance(centre, frame.eye.xyz);
    let far = select(1.0 - smoothstep(28.0, 64.0, dist), 1.0 - smoothstep(14.0, 40.0, dist), kind > 2.5);
    alpha = alpha * fade * far;
    out.colour = colour;
    out.alpha = alpha;
    out.effect = vec2<f32>(kind, phase);
    let offset = (frame.cam_right.xyz * out.corner.x + frame.cam_up.xyz * out.corner.y) * size;
    out.clip = frame.view_proj * vec4<f32>(centre + offset, 1.0);
    return out;
}

@fragment
fn fs_sprite(in: Sprite) -> @location(0) vec4<f32> {
    var a = 1.0 - smoothstep(0.55, 1.0, length(in.corner));
    if (in.effect.x < 1.5) {
        // A leaf: a small ellipse turned by its tumble.
        let c = cos(in.effect.y);
        let s = sin(in.effect.y);
        let q = vec2<f32>(in.corner.x * c - in.corner.y * s, in.corner.x * s + in.corner.y * c);
        a = 1.0 - smoothstep(0.6, 1.0, length(vec2<f32>(q.x / 0.95, q.y / 0.45)));
    } else if (in.effect.x > 2.5) {
        a = 1.0 - smoothstep(0.3, 1.0, length(in.corner));
    }
    return vec4<f32>(in.colour, in.alpha * max(a, 0.0));
}
"#;

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::expect_used)]
mod tests {
    use super::*;

    fn plant(name: &str, at: [f32; 3]) -> crate::scene::Node {
        crate::scene::Node {
            mesh: 0,
            transform: Mat4::from_translation(crate::math::Vec3::new(at[0], at[1], at[2])),
            kind: NodeKind::Object,
            label: name.to_string(),
            skinned: false,
        }
    }

    fn scene_with(names: &[(&str, [f32; 3])]) -> crate::scene::Scene {
        let mut scene = crate::scene::Scene::empty();
        for (name, at) in names {
            // The mesh carries a placement label; the plant is named by its material, as a
            // placed object's is (`Material::classify`).
            let mut material =
                crate::scene::Material::flat(Some((*name).to_string()), [1.0, 1.0, 1.0, 1.0]);
            material.sway = crate::scene::foliage_sway(Some(name), None);
            material.swing = crate::environment::SwingKind::of_name(name);
            scene.materials.push(material);
            let mesh = crate::scene::Mesh {
                name: format!("{name} at 1,1"),
                vertices: Vec::new(),
                indices: Vec::new(),
                submeshes: vec![crate::scene::SubMeshRange {
                    first_index: 0,
                    index_count: 0,
                    material: scene.materials.len() - 1,
                }],
                skin: None,
            };
            scene.meshes.push(std::sync::Arc::new(mesh));
            let mut node = plant(name, *at);
            node.mesh = scene.meshes.len() - 1;
            scene.nodes.push(node);
        }
        scene
    }

    #[test]
    fn only_woody_plants_shed_leaves() {
        assert!(leaf_source(Some("nature_tree_beech_large_id2"), None));
        assert!(leaf_source(Some("nature_bush_cassia_01"), None));
        assert!(!leaf_source(Some("nature_grass_dry_01"), None));
        assert!(!leaf_source(Some("nature_reed_01"), None));
        assert!(!leaf_source(Some("object_house_human_hut"), None));
        assert!(!leaf_source(None, None));
    }

    #[test]
    fn the_gather_keeps_the_nearest_trees_then_the_fires() {
        let scene = scene_with(&[
            ("nature_tree_beech_large_id2", [10.0, 0.0, 0.0]),
            ("nature_tree_fir_large_id2", [2.0, 0.0, 0.0]),
            ("object_house_human_hut", [1.0, 0.0, 0.0]),
        ]);
        let fires = vec![[1.5f32, 1.0, 0.0], [200.0, 0.0, 0.0]];
        let out = gather(&scene, fires.into_iter(), [0.0, 0.0, 0.0], REACH);
        assert_eq!(out.len(), 3, "two trees and one fire in reach");
        assert_eq!(out[0][0], 2.0, "the nearest tree first");
        assert_eq!(out[0][3], 1.0);
        assert!(
            (out[0][1] - 3.0).abs() < 1e-5,
            "the leaves spawn over the crown"
        );
        assert_eq!(out[1][0], 10.0);
        assert_eq!(out[2][3], 2.0, "the fire comes after the trees");
        assert_eq!(trees_of(&out), 2);
    }

    #[test]
    fn the_level_caps_the_slots() {
        assert_eq!(slots_for(crate::quality::Ambient::Off), 0);
        assert_eq!(slots_for(crate::quality::Ambient::Low), LOW_SLOTS);
        assert_eq!(slots_for(crate::quality::Ambient::High), HIGH_SLOTS);
    }

    #[test]
    fn the_gather_key_moves_with_the_clock_the_nodes_and_the_eye() {
        let a = Gather::of(1.0, 10, [0.0, 0.0, 0.0]).expect("a key");
        let b = Gather::of(1.2, 10, [0.0, 0.0, 0.0]).expect("a key");
        let c = Gather::of(1.0, 11, [0.0, 0.0, 0.0]).expect("a key");
        let d = Gather::of(1.0, 10, [4.0, 0.0, 0.0]).expect("a key");
        assert_eq!(a, b, "half a second is one gather");
        assert_ne!(a, c, "a new node gathers again");
        assert_ne!(a, d, "a moved eye gathers again");
        assert!(Gather::of(f64::NAN, 1, [0.0; 3]).is_none());
    }
}
