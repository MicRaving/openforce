// SPDX-License-Identifier: GPL-3.0-or-later
//! The fog of war veil (FOG-01; the look is ours, the levels are the original's).
//!
//! The game publishes the map's ground once ([`set_map`]) and the player's lit level per cell
//! whenever the fog changes ([`set_light`]: `sf_game::fog::FogOfWar::light_plane`, the
//! original's `0xFF` seen, `0xC0`/`0x80`/`0x40` rim, `0x3F` explored, 0 unexplored), and says
//! whether the current camera shows the fog at all ([`set_shown`]: the engine switches the fog's
//! drawing off in the third-person, scripted and dialog cameras, `0x007A5B80` ->
//! `0x0089A40B` -> `0x008990FE`).
//!
//! The veil is a **screen-space pass**: the scene resolves into the veil's own colour target,
//! and one full-screen triangle rebuilds each pixel's world position from the scene's depth,
//! reads the level from a per-cell texture and writes the fogged picture to the frame. No map
//! geometry is drawn, the CPU never walks the map per frame, and when the fog is off or the
//! camera hides it the pass is skipped (the scene resolves straight to the frame).
//!
//! Transitions run on the GPU: the level textures hold the previous and the next level, the
//! shader blends them over `effects.veil_ease_seconds`; a new level first bakes the blend reached so far
//! into a spare texture (one small pass), so a change half-way never jumps. Switching the camera
//! fades the whole veil in or out over `effects.veil_fade_seconds`.
//!
//! * [`Look::Modern`]: unexplored ground under a dark, slowly drifting mist that pools in the
//!   dips of the ground; explored ground desaturated, darkened and slightly cooled under a thin
//!   mist; the seen area's edge soft (cubic B-spline filtering of the level, the original's
//!   three-cell rim, an animated noise warp of the edge) with a faint haze along it; tall things
//!   (trees, roofs) stand out of the fog a little earlier than the ground (height-aware edge).
//! * [`Look::Original`]: the original's rule, the picture multiplied by the level (black where
//!   unexplored, a quarter of the light where explored, the rim's ramp), no motion.
//!
//! The fog never covers the ocean body (round 40 J12): the sea spans every cell whose ground
//! stands under the sea plane, inside the map's cells and out, and the veil fades out over the
//! beach's own height band at the shoreline — no cell-row or map-border edge. Land and inland
//! lakes (a lake's bed lies above the sea plane) keep the fog; the engine's own test answers
//! "show" for a cell outside the grid (`0x0089913F`, FOG-01), and it binds the fog texture on
//! the water draws, so what water fogs there is the lakes', not the sea's.

use std::num::NonZeroU64;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::error::R;
use crate::math::{Mat4, Vec3};

/// Seconds a level change takes on screen: the `effects.veil_ease_seconds` key (round 47).
fn ease_seconds() -> f32 {
    sf_config::f32(sf_config::effects::VEIL_EASE_SECONDS)
}
/// Seconds the veil takes to fade in or out when the camera switches it:
/// `effects.veil_fade_seconds`.
fn fade_seconds() -> f32 {
    sf_config::f32(sf_config::effects::VEIL_FADE_SECONDS)
}
/// How many level textures rotate (previous, next, the bake target, the upload target).
const SLOTS: usize = 4;

/// Which fog look to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Look {
    /// Mist, desaturated explored ground, soft animated edges.
    #[default]
    Modern,
    /// The original's levels multiplied in, no motion.
    Original,
    /// No veil at all (the cloaking stays): `OPENFORCE_FOG_LOOK=off`, for measuring the veil.
    Off,
}

struct Shared {
    map_gen: u64,
    map: Option<Arc<VeilMap>>,
    light_gen: u64,
    light: Option<Arc<Vec<u8>>>,
    look: Look,
    shown: bool,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    map_gen: 0,
    map: None,
    light_gen: 0,
    light: None,
    look: Look::Modern,
    shown: true,
});

/// What the last frame's veil cost (the perf report reads it).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VeilStats {
    /// The composite pass ran this frame.
    pub drawn: bool,
    /// CPU time of [`FogVeilGpu::prepare`], microseconds.
    pub prepare_us: f32,
    /// Bytes uploaded this frame (a new level plane, the map's heights).
    pub uploaded: usize,
    /// GPU memory the veil holds, bytes.
    pub resident: usize,
}

static STATS: Mutex<VeilStats> = Mutex::new(VeilStats {
    drawn: false,
    prepare_us: 0.0,
    uploaded: 0,
    resident: 0,
});

/// The last frame's veil cost.
pub fn stats() -> VeilStats {
    STATS.lock().map(|s| *s).unwrap_or_default()
}

/// The ground the veil follows.
pub struct VeilMap {
    pub side: u16,
    /// Ground height per cell, in world units, row-major `side * side`.
    pub heights: Vec<f32>,
    /// The lowest of them.
    pub floor: f32,
    /// World units per cell.
    pub cell_size: f32,
}

/// Publish the map the fog covers (once per map). Heights are in world units.
pub fn set_map(side: u16, heights: Vec<f32>, cell_size: f32) {
    if usize::from(side) * usize::from(side) != heights.len() || side < 2 {
        return;
    }
    if let Ok(mut s) = SHARED.lock() {
        s.map_gen += 1;
        let floor = heights.iter().copied().fold(f32::INFINITY, f32::min);
        s.map = Some(Arc::new(VeilMap {
            side,
            floor,
            heights,
            cell_size,
        }));
        s.light = None;
    }
}

/// Publish the player's lit level, `side * side` bytes (the original's levels, see the module
/// note).
pub fn set_light(light: Arc<Vec<u8>>) {
    if let Ok(mut s) = SHARED.lock() {
        s.light_gen += 1;
        s.light = Some(light);
    }
}

/// Whether the current camera shows the fog (off in the third-person, scripted and dialog
/// cameras). The veil fades over `effects.veil_fade_seconds`.
pub fn set_shown(shown: bool) {
    if let Ok(mut s) = SHARED.lock() {
        s.shown = shown;
    }
}

/// Whether the fog is meant to show now (what [`set_shown`] last said).
pub fn shown() -> bool {
    SHARED.lock().map_or(true, |s| s.shown)
}

/// Stop drawing the veil (fog off, a map without fog).
pub fn clear() {
    if let Ok(mut s) = SHARED.lock() {
        s.light = None;
        s.light_gen += 1;
    }
}

/// Choose the look.
pub fn set_look(look: Look) {
    if let Ok(mut s) = SHARED.lock() {
        s.look = look;
    }
}

/// The look in force.
pub fn look() -> Look {
    SHARED.lock().map_or(Look::Modern, |s| s.look)
}

/// The inverse of a 4x4 matrix (2x2 sub-determinants, in f64); `None` when it is singular. The
/// layout is whatever the caller's is: the inverse of the transpose is the transpose of the
/// inverse.
pub fn invert(m: &[[f32; 4]; 4]) -> Option<[[f32; 4]; 4]> {
    let w = |v: [f32; 4]| v.map(f64::from);
    let [[a00, a01, a02, a03], [a10, a11, a12, a13], [a20, a21, a22, a23], [a30, a31, a32, a33]] =
        m.map(w);
    let s0 = a00 * a11 - a10 * a01;
    let s1 = a00 * a12 - a10 * a02;
    let s2 = a00 * a13 - a10 * a03;
    let s3 = a01 * a12 - a11 * a02;
    let s4 = a01 * a13 - a11 * a03;
    let s5 = a02 * a13 - a12 * a03;
    let c5 = a22 * a33 - a32 * a23;
    let c4 = a21 * a33 - a31 * a23;
    let c3 = a21 * a32 - a31 * a22;
    let c2 = a20 * a33 - a30 * a23;
    let c1 = a20 * a32 - a30 * a22;
    let c0 = a20 * a31 - a30 * a21;
    let det = s0 * c5 - s1 * c4 + s2 * c3 + s3 * c2 - s4 * c1 + s5 * c0;
    if det.abs() < 1e-30 || !det.is_finite() {
        return None;
    }
    let k = 1.0 / det;
    let rows = [
        [
            a11 * c5 - a12 * c4 + a13 * c3,
            -a01 * c5 + a02 * c4 - a03 * c3,
            a31 * s5 - a32 * s4 + a33 * s3,
            -a21 * s5 + a22 * s4 - a23 * s3,
        ],
        [
            -a10 * c5 + a12 * c2 - a13 * c1,
            a00 * c5 - a02 * c2 + a03 * c1,
            -a30 * s5 + a32 * s2 - a33 * s1,
            a20 * s5 - a22 * s2 + a23 * s1,
        ],
        [
            a10 * c4 - a11 * c2 + a13 * c0,
            -a00 * c4 + a01 * c2 - a03 * c0,
            a30 * s4 - a31 * s2 + a33 * s0,
            -a20 * s4 + a21 * s2 - a23 * s0,
        ],
        [
            -a10 * c3 + a11 * c1 - a12 * c0,
            a00 * c3 - a01 * c1 + a02 * c0,
            -a30 * s3 + a31 * s1 - a32 * s0,
            a20 * s3 - a21 * s1 + a22 * s0,
        ],
    ];
    Some(rows.map(|r| r.map(|v| (v * k) as f32)))
}

/// Move `value` toward `target` at `rate` per second.
fn approach(value: f32, target: f32, dt: f32, rate: f32) -> f32 {
    let step = (rate * dt).max(0.0);
    value + (target - value).clamp(-step, step)
}

/// The two spare slots besides `prev` and `next`: the bake target, then the upload target.
fn spare_slots(prev: usize, next: usize) -> (usize, usize) {
    let mut free = (0..SLOTS).filter(|s| *s != prev && *s != next);
    let a = free.next().unwrap_or(0);
    let b = free.next().unwrap_or(1);
    (a, b)
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct VeilUniform {
    /// The inverse view-projection (the frame's layout).
    inv_view_proj: [[f32; 4]; 4],
    /// Eye xyz, time in seconds.
    eye: [f32; 4],
    /// Map side in cells, world units per cell, the level blend (0 previous .. 1 next), the
    /// veil's strength (0 off .. 1 on).
    grid: [f32; 4],
    /// Look (0 modern, 1 original), 1 when the frame is sRGB (the shader works in linear light),
    /// the map's lowest ground height (pixels with no depth are fogged where the view ray meets
    /// it), the sea's level (the open ocean's pass-through test).
    misc: [f32; 4],
}

struct SceneTarget {
    size: (u32, u32),
    view: wgpu::TextureView,
    depth: Option<wgpu::TextureView>,
}

struct Inner {
    map_gen: u64,
    light_gen: u64,
    side: u32,
    levels: Vec<wgpu::TextureView>,
    level_textures: Vec<wgpu::Texture>,
    heights: Option<wgpu::TextureView>,
    prev: usize,
    next: usize,
    blend: f32,
    strength: f32,
    scene: Option<SceneTarget>,
    /// The simulated second the veil last ran for (r47: the mist phase, and the fade's step).
    time: f32,
}

/// What the composite needs this frame (from [`FogVeilGpu::prepare`]).
pub struct VeilFrame {
    scene: wgpu::TextureView,
    /// The single-sample depth target a frame without multisampling draws into.
    depth: Option<wgpu::TextureView>,
    prev: wgpu::TextureView,
    next: wgpu::TextureView,
    heights: wgpu::TextureView,
}

impl VeilFrame {
    /// The colour target the scene resolves into while the veil is on.
    pub fn scene_target(&self) -> &wgpu::TextureView {
        &self.scene
    }

    /// The depth target the scene draws into when the frame has no multisampling (the frame's
    /// own depth cannot be sampled); `None` with multisampling (the frame's multisampled depth
    /// is read).
    pub fn depth_target(&self) -> Option<&wgpu::TextureView> {
        self.depth.as_ref()
    }
}

/// The veil's pipelines and per-map resources.
pub struct FogVeilGpu {
    composite: wgpu::RenderPipeline,
    composite_bgl: wgpu::BindGroupLayout,
    bake: wgpu::RenderPipeline,
    bake_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    bake_uniform: wgpu::Buffer,
    target_format: wgpu::TextureFormat,
    samples: u32,
    inner: Mutex<Inner>,
}

fn layout_entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    }
}

fn float_texture(filterable: bool) -> wgpu::BindingType {
    wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    }
}

fn uniform_entry(binding: u32, size: usize) -> wgpu::BindGroupLayoutEntry {
    layout_entry(
        binding,
        wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new(size as u64),
        },
    )
}

fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    source: &str,
    bgl: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_full"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

impl FogVeilGpu {
    /// `samples` is the scene's sample count: with multisampling the veil reads the frame's
    /// multisampled depth; without, the scene draws into the veil's own single-sample colour and
    /// depth targets (the frame's depth is not sampleable) and the veil reads those.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat, samples: u32) -> R<Self> {
        let composite_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render fog veil layout"),
            entries: &[
                uniform_entry(0, std::mem::size_of::<VeilUniform>()),
                layout_entry(1, float_texture(true)),
                layout_entry(2, float_texture(true)),
                layout_entry(3, float_texture(false)),
                layout_entry(4, float_texture(false)),
                layout_entry(
                    5,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: samples > 1,
                    },
                ),
                layout_entry(
                    6,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let bake_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render fog veil bake layout"),
            entries: &[
                uniform_entry(0, 16),
                layout_entry(1, float_texture(true)),
                layout_entry(2, float_texture(true)),
            ],
        });
        let source = veil_source(samples > 1);
        let composite = fullscreen_pipeline(
            device,
            "sf-render fog veil",
            &source,
            &composite_bgl,
            target_format,
        );
        let bake = fullscreen_pipeline(
            device,
            "sf-render fog veil bake",
            BAKE_WGSL,
            &bake_bgl,
            wgpu::TextureFormat::R8Unorm,
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render fog veil sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render fog veil uniform"),
            size: std::mem::size_of::<VeilUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bake_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render fog veil bake uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            composite,
            composite_bgl,
            bake,
            bake_bgl,
            sampler,
            uniform,
            bake_uniform,
            target_format,
            samples,
            inner: Mutex::new(Inner {
                map_gen: 0,
                light_gen: 0,
                side: 0,
                levels: Vec::new(),
                level_textures: Vec::new(),
                heights: None,
                prev: 0,
                next: 1,
                blend: 1.0,
                strength: 0.0,
                scene: None,
                time: 0.0,
            }),
        })
    }

    fn plane(
        device: &wgpu::Device,
        side: u32,
        format: wgpu::TextureFormat,
        render: bool,
        label: &str,
    ) -> wgpu::Texture {
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        if render {
            usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
        }
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    }

    /// Bring the veil up to date for this frame; `None` when nothing is to be drawn (no fog, the
    /// camera hides it and the fade is over, or the look is off). `view_proj` is the
    /// frame's view-projection, `size` the frame's pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view_proj: Mat4,
        eye: Vec3,
        size: (u32, u32),
        sim: f32,
    ) -> Option<VeilFrame> {
        let started = Instant::now();
        let mut uploaded = 0usize;
        let frame = self.prepare_inner(
            device,
            queue,
            encoder,
            view_proj,
            eye,
            size,
            sim,
            &mut uploaded,
        );
        let resident = self.inner.lock().map_or(0, |i| {
            let side = i.side as usize;
            let scene = i.scene.as_ref().map_or(0, |s| {
                s.size.0 as usize
                    * s.size.1 as usize
                    * self.target_format.block_copy_size(None).unwrap_or(4) as usize
            });
            side * side * (SLOTS + 4) + scene
        });
        if let Ok(mut s) = STATS.lock() {
            *s = VeilStats {
                drawn: frame.is_some(),
                prepare_us: started.elapsed().as_secs_f32() * 1e6,
                uploaded,
                resident,
            };
        }
        frame
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_inner(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view_proj: Mat4,
        eye: Vec3,
        size: (u32, u32),
        sim: f32,
        uploaded: &mut usize,
    ) -> Option<VeilFrame> {
        let (map_gen, map, light_gen, light, look, shown) = {
            let s = SHARED.lock().ok()?;
            (
                s.map_gen,
                s.map.clone(),
                s.light_gen,
                s.light.clone(),
                s.look,
                s.shown,
            )
        };
        let mut inner = self.inner.lock().ok()?;
        // The veil runs on the same simulated clock as the weather and the water (r47): the wall
        // clock made two runs of one scenario draw the mist at different phases and the fade at
        // different points, so `--twice` saw a level of difference over the whole frame. `sim`
        // advances with the sim tick, which a scenario pins (`set_weather_clock`).
        let dt = (sim - inner.time).clamp(0.0, 0.1);
        inner.time = sim;
        let (Some(map), Some(light)) = (map, light) else {
            inner.strength = 0.0;
            return None;
        };
        if size.0 == 0 || size.1 == 0 || look == Look::Off {
            return None;
        }
        let side = u32::from(map.side);
        if light.len() != (side as usize) * (side as usize) {
            return None;
        }
        let target = if shown { 1.0 } else { 0.0 };
        inner.strength = approach(inner.strength, target, dt, 1.0 / fade_seconds());
        if inner.strength <= 0.0 && target <= 0.0 {
            return None;
        }
        if inner.map_gen != map_gen || inner.heights.is_none() {
            let heights = Self::plane(
                device,
                side,
                wgpu::TextureFormat::R32Float,
                false,
                "sf-render fog veil heights",
            );
            let bytes: Vec<u8> = map.heights.iter().flat_map(|h| h.to_le_bytes()).collect();
            write(queue, &heights, side, 4, &bytes);
            *uploaded += bytes.len();
            inner.heights = Some(heights.create_view(&wgpu::TextureViewDescriptor::default()));
            inner.level_textures = (0..SLOTS)
                .map(|_| {
                    Self::plane(
                        device,
                        side,
                        wgpu::TextureFormat::R8Unorm,
                        true,
                        "sf-render fog veil level",
                    )
                })
                .collect();
            inner.levels = inner
                .level_textures
                .iter()
                .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()))
                .collect();
            inner.map_gen = map_gen;
            inner.light_gen = 0;
            inner.side = side;
        }
        if inner.light_gen != light_gen {
            if inner.light_gen == 0 {
                // The first sight of a map shows its fog as it stands.
                let (prev, next) = (0, 1);
                for slot in [prev, next] {
                    if let Some(t) = inner.level_textures.get(slot) {
                        write(queue, t, side, 1, &light);
                    }
                }
                *uploaded += light.len() * 2;
                inner.prev = prev;
                inner.next = next;
                inner.blend = 1.0;
            } else {
                // Bake the blend reached so far, then ease from it to the new level.
                let (baked, fresh) = spare_slots(inner.prev, inner.next);
                queue.write_buffer(
                    &self.bake_uniform,
                    0,
                    bytemuck::cast_slice(&[inner.blend, 0.0f32, 0.0, 0.0]),
                );
                if let (Some(a), Some(b), Some(out)) = (
                    inner.levels.get(inner.prev),
                    inner.levels.get(inner.next),
                    inner.levels.get(baked),
                ) {
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("sf-render fog veil bake group"),
                        layout: &self.bake_bgl,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: self.bake_uniform.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(a),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::TextureView(b),
                            },
                        ],
                    });
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("sf-render fog veil bake"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: out,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        ..Default::default()
                    });
                    pass.set_pipeline(&self.bake);
                    pass.set_bind_group(0, &group, &[]);
                    pass.draw(0..3, 0..1);
                }
                if let Some(t) = inner.level_textures.get(fresh) {
                    write(queue, t, side, 1, &light);
                }
                *uploaded += light.len();
                inner.prev = baked;
                inner.next = fresh;
                inner.blend = 0.0;
            }
            inner.light_gen = light_gen;
        }
        inner.blend = approach(inner.blend, 1.0, dt, 1.0 / ease_seconds());
        let fresh_target = inner.scene.as_ref().is_none_or(|s| s.size != size);
        if fresh_target {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("sf-render fog veil scene"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.target_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let depth = (self.samples <= 1).then(|| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("sf-render fog veil depth"),
                        size: wgpu::Extent3d {
                            width: size.0,
                            height: size.1,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Depth32Float,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&wgpu::TextureViewDescriptor::default())
            });
            inner.scene = Some(SceneTarget {
                size,
                view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
                depth,
            });
        }
        let inv = invert(&view_proj.0)?;
        queue.write_buffer(
            &self.uniform,
            0,
            bytemuck::bytes_of(&VeilUniform {
                inv_view_proj: inv,
                eye: [eye.x, eye.y, eye.z, inner.time],
                grid: [side as f32, map.cell_size, inner.blend, inner.strength],
                misc: [
                    if look == Look::Original { 1.0 } else { 0.0 },
                    if self.target_format.is_srgb() {
                        1.0
                    } else {
                        0.0
                    },
                    map.floor,
                    crate::fluid::sea_level(),
                ],
            }),
        );
        Some(VeilFrame {
            scene: inner.scene.as_ref()?.view.clone(),
            depth: inner.scene.as_ref()?.depth.clone(),
            prev: inner.levels.get(inner.prev)?.clone(),
            next: inner.levels.get(inner.next)?.clone(),
            heights: inner.heights.clone()?,
        })
    }

    /// Draw the fogged picture: the scene the frame resolved into
    /// [`VeilFrame::scene_target`], with `depth` (the frame's multisampled depth, stored), into
    /// `target`.
    pub fn composite(
        &self,
        frame: &VeilFrame,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        target: &wgpu::TextureView,
    ) {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render fog veil group"),
            layout: &self.composite_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&frame.prev),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&frame.next),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&frame.heights),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&frame.scene),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(
                        frame.depth.as_ref().unwrap_or(depth),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sf-render fog veil"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn write(queue: &wgpu::Queue, texture: &wgpu::Texture, side: u32, texel: u32, bytes: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(side * texel),
            rows_per_image: Some(side),
        },
        wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
    );
}

/// The bake: the blend of two level planes at the uniform's `x`.
pub const BAKE_WGSL: &str = r#"
struct Bake { t: vec4<f32> };
@group(0) @binding(0) var<uniform> bake: Bake;
@group(0) @binding(1) var a: texture_2d<f32>;
@group(0) @binding(2) var b: texture_2d<f32>;

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(pos.xy);
    let v = mix(textureLoad(a, px, 0).r, textureLoad(b, px, 0).r, clamp(bake.t.x, 0.0, 1.0));
    return vec4<f32>(v, 0.0, 0.0, 1.0);
}
"#;

/// The composite shader for a multisampled (`true`) or a single-sample depth: the same source
/// with the depth binding's type swapped (`textureLoad`'s last argument is the sample index of
/// the one and the mip level of the other, 0 in both).
pub fn veil_source(multisampled: bool) -> String {
    if multisampled {
        VEIL_WGSL.to_string()
    } else {
        VEIL_WGSL.replace("texture_depth_multisampled_2d", "texture_depth_2d")
    }
}

/// The composite: the scene's pixel, its world position from the depth, the level there.
pub const VEIL_WGSL: &str = r#"
struct Veil {
    inv_view_proj: mat4x4<f32>,
    eye: vec4<f32>,  // xyz eye, w time
    grid: vec4<f32>, // side, cell size, level blend, strength
    misc: vec4<f32>, // x: 1 = the original look, y: 1 = an sRGB frame, z: the lowest ground, w: the sea's level
};
@group(0) @binding(0) var<uniform> veil: Veil;
@group(0) @binding(1) var prev_level: texture_2d<f32>;
@group(0) @binding(2) var next_level: texture_2d<f32>;
@group(0) @binding(3) var heights: texture_2d<f32>;
@group(0) @binding(4) var scene: texture_2d<f32>;
@group(0) @binding(5) var depth: texture_depth_multisampled_2d;
@group(0) @binding(6) var samp: sampler;

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

// The level (0..1) at a texture coordinate, the previous and the next plane blended.
fn level_uv(uv: vec2<f32>) -> f32 {
    let a = textureSampleLevel(prev_level, samp, uv, 0.0).r;
    let b = textureSampleLevel(next_level, samp, uv, 0.0).r;
    return mix(a, b, veil.grid.z);
}

// Cubic B-spline filtering from four bilinear taps: no cell grid shows through the edge.
fn level_smooth(cell: vec2<f32>) -> f32 {
    let side = veil.grid.x;
    let t = cell;
    let i = floor(t);
    let f = t - i;
    let f2 = f * f;
    let f3 = f2 * f;
    let w0 = (1.0 - 3.0 * f + 3.0 * f2 - f3) / 6.0;
    let w1 = (4.0 - 6.0 * f2 + 3.0 * f3) / 6.0;
    let w2 = (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3) / 6.0;
    let w3 = f3 / 6.0;
    let g0 = w0 + w1;
    let g1 = w2 + w3;
    let h0 = (i - 1.0 + w1 / max(g0, vec2<f32>(1e-5)) + 0.5) / side;
    let h1 = (i + 1.0 + w3 / max(g1, vec2<f32>(1e-5)) + 0.5) / side;
    let a = level_uv(vec2<f32>(h0.x, h0.y));
    let b = level_uv(vec2<f32>(h1.x, h0.y));
    let c = level_uv(vec2<f32>(h0.x, h1.y));
    let d = level_uv(vec2<f32>(h1.x, h1.y));
    return g0.y * (g0.x * a + g1.x * b) + g1.y * (g0.x * c + g1.x * d);
}

// The ground height under a cell position (bilinear over the cell corners).
fn ground(cell: vec2<f32>) -> f32 {
    let n = i32(veil.grid.x) - 1;
    let c = clamp(cell, vec2<f32>(0.0), vec2<f32>(f32(n)));
    let i = vec2<i32>(floor(c));
    let j = min(i + vec2<i32>(1), vec2<i32>(n));
    let f = c - floor(c);
    let h00 = textureLoad(heights, i, 0).r;
    let h10 = textureLoad(heights, vec2<i32>(j.x, i.y), 0).r;
    let h01 = textureLoad(heights, vec2<i32>(i.x, j.y), 0).r;
    let h11 = textureLoad(heights, j, 0).r;
    return mix(mix(h00, h10, f.x), mix(h01, h11, f.x), f.y);
}

// How much of the pixel is the ocean body (round 40 J12): the sea covers every cell whose
// ground stands under the sea plane (`misc.w`), and the void ring past the map's cells with it.
// The share fades over a one-unit height band at the shoreline — the beach's own contour, no
// cell-row edge — and is exact (1) past the map's cells, where the engine's fog test shows
// everything (0x0089913F, 0x006FE5B0).
fn ocean_share(cell: vec2<f32>) -> f32 {
    let side = veil.grid.x;
    let outside = max(max(-cell.x, cell.x - side), max(-cell.y, cell.y - side));
    if (outside > 0.0) {
        return 1.0;
    }
    let g = ground(cell);
    return 1.0 - smoothstep(veil.misc.w - 0.5, veil.misc.w + 0.5, g);
}

fn hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x);
}
fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2<f32>(1.0, 0.0)), u.x),
               mix(hash(i + vec2<f32>(0.0, 1.0)), hash(i + vec2<f32>(1.0, 1.0)), u.x), u.y);
}
fn fbm(p: vec2<f32>) -> f32 {
    return 0.55 * vnoise(p) + 0.30 * vnoise(p * 2.07 + 7.3) + 0.15 * vnoise(p * 4.31 + 3.1);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(pos.xy);
    let colour = textureLoad(scene, px, 0);
    let c = colour.rgb;
    let d = textureLoad(depth, px, 0);
    let strength = veil.grid.w;
    if (strength <= 0.0) {
        return colour;
    }
    let size = vec2<f32>(textureDimensions(scene));
    let ndc = vec2<f32>(pos.x / size.x * 2.0 - 1.0, 1.0 - pos.y / size.y * 2.0);
    var p: vec3<f32>;
    if (d >= 1.0) {
        // Nothing solid here (the sky, or water, which writes no depth): the view ray meets
        // the map's lowest ground level, or it is the sky and keeps its picture. The pixel's
        // own water is where the ray crosses the sea's plane: over the ocean body the veil
        // does not act at all (round 40 J12), a lake sits higher on its bed and keeps its fog.
        let f = veil.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
        let dir = f.xyz / f.w - veil.eye.xyz;
        if (dir.y >= -1e-4) {
            return colour;
        }
        let k = (veil.misc.z - veil.eye.y) / dir.y;
        if (k <= 0.0) {
            return colour;
        }
        let sea_k = (veil.misc.w - veil.eye.y) / dir.y;
        if (sea_k > 0.0 && sea_k < k) {
            let qc = (veil.eye.xyz + dir * sea_k).xz / veil.grid.y;
            if (ocean_share(qc) > 0.999) {
                return colour;
            }
        }
        p = veil.eye.xyz + dir * k;
    } else {
        let w = veil.inv_view_proj * vec4<f32>(ndc, d, 1.0);
        p = w.xyz / w.w;
    }
    let cell = p.xz / veil.grid.y;
    let side = veil.grid.x;
    // The level lives on the map's cells; a position outside them (the open ocean, the void
    // ring) is never fogged — the engine's own test shows it (0x0089913F, 0x006FE5B0).
    if (cell.x < 0.0 || cell.y < 0.0 || cell.x >= side || cell.y >= side) {
        return colour;
    }
    // The ocean body (round 40 J12): the sea covers every cell whose ground stands under the
    // sea plane, and the fog of war never darkens sea water — the fog on a coast ends at the
    // shore, fading over the beach's own height band, with no cell-row edge.
    let dry = 1.0 - ocean_share(cell);
    if (veil.misc.x > 0.5) {
        // The original: the picture lit by the level texture (`0x0089A79C`), black where
        // unexplored, a quarter of the light where explored.
        // The engine multiplied in gamma space: in linear light the level is raised to 2.2, so
        // explored ground keeps a quarter of its displayed brightness.
        let l = level_uv((cell + vec2<f32>(0.5)) / side);
        let k = select(l, pow(l, 2.2), veil.misc.y > 0.5);
        return vec4<f32>(mix(c, c * k, strength * dry), colour.a);
    }
    // Ground seen all around (the warp and the filter reach about three cells): the picture
    // as it is, without the mist's work (most of a strategic view).
    let c0 = (cell + vec2<f32>(0.5)) / side;
    let r = 3.2 / side;
    let lit = min(min(level_uv(c0), level_uv(c0 + vec2<f32>(r, r))), min(min(level_uv(c0 + vec2<f32>(-r, r)),
        level_uv(c0 + vec2<f32>(r, -r))), level_uv(c0 - vec2<f32>(r, r))));
    if (lit >= 0.999) {
        return colour;
    }
    let t = veil.eye.w;
    // The edge wanders a little: the level is read through a slow noise warp (in cells).
    let q = p.xz * 0.07;
    let warp = vec2<f32>(fbm(q + vec2<f32>(0.21, 0.13) * t), fbm(q + vec2<f32>(31.7, 11.3) - vec2<f32>(0.17, 0.23) * t)) - 0.5;
    let raw = level_smooth(cell + warp * 2.2);
    // Height-aware: what stands above the ground (trees, roofs, bodies) comes out of the fog
    // a little before the ground does, so the edge reads as a layer, not a decal.
    let g = ground(cell);
    let above = max(p.y - g, 0.0);
    let l = clamp(raw + smoothstep(0.4, 7.0, above) * 0.14, 0.0, 1.0);
    // The three looks: unexplored (0), explored (0x3F = 0.25), seen (1); the rim between.
    let explored = smoothstep(0.015, 0.22, l);
    let seen = smoothstep(0.28, 0.85, l);
    // How much known ground lies around: the mist is lighter near it and deepens further in.
    var near = 0.0;
    for (var k = 0; k < 8; k = k + 1) {
        let a = f32(k) * 0.7853982 + 0.39;
        near = near + level_uv((cell + vec2<f32>(cos(a), sin(a)) * 8.0 + vec2<f32>(0.5)) / side);
    }
    let deep_in = 1.0 - smoothstep(0.0, 0.30, max(near * 0.125, raw));
    // Two mist sheets, anchored to the ground point and drifting with time only (render2-r66).
    // They were read where the view ray crossed 2.5 and 6.5 units above the ground, so they slid
    // against the ground with every camera move - by `2.5 / rise` of the eye's horizontal
    // distance, several units at the flat rays of a strategic view's top and little at its
    // bottom: on a tall cliff the dark mist slid across the face as the view panned (the owner's
    // shoreline finding, `Screenshots/shoreline.png`). The original's veil is the level texture
    // multiplied in world space, with no motion (0x0089A79C, FOG-01); ours keeps its drift but,
    // like the original, depends on the world position, never on the camera.
    let s1 = p.xz;
    let s2 = p.xz + vec2<f32>(37.0, 19.0);
    // The near sheet is domain-warped, so it curls into wisps instead of round blobs.
    let curl = vec2<f32>(
        fbm(s1 * 0.030 + vec2<f32>(0.05, 0.02) * t),
        fbm(s1 * 0.030 + vec2<f32>(7.1, 3.7) - vec2<f32>(0.03, 0.04) * t),
    );
    let n1 = fbm(s1 * 0.075 + curl * 2.4 + vec2<f32>(0.16, 0.07) * t);
    let n2 = fbm(s2 * 0.032 - vec2<f32>(0.10, 0.05) * t + vec2<f32>(17.0, 5.0));
    let n3 = fbm(p.xz * 0.13 + vec2<f32>(0.05, -0.08) * t);
    let around = 0.25 * (ground(cell + vec2<f32>(9.0, 0.0)) + ground(cell - vec2<f32>(9.0, 0.0))
        + ground(cell + vec2<f32>(0.0, 9.0)) + ground(cell - vec2<f32>(0.0, 9.0)));
    let dip = clamp((around - g) * 0.25 + 0.5, 0.0, 1.0);
    let wisps = smoothstep(0.36, 0.80, 0.6 * n1 + 0.4 * n2);
    let density = clamp(wisps * (0.70 + 0.30 * dip) + 0.10 * (n3 - 0.5), 0.0, 1.0);
    let void_tone = vec3<f32>(0.0035, 0.0045, 0.0085);
    let mist_tone = vec3<f32>(0.058, 0.066, 0.086);
    let base = mix(mist_tone * 0.32, void_tone, deep_in);
    let mist = base + mist_tone * density * (0.95 - 0.55 * deep_in);
    let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    // Unexplored: the mist, the ground's shape barely showing through near the known ground.
    let unexplored = mist + vec3<f32>(luma) * 0.035 * (1.0 - deep_in);
    // Explored: desaturated, darkened, cooled, a thin mist drifting over it.
    let grey = mix(vec3<f32>(luma), c, 0.25) * vec3<f32>(0.88, 0.95, 1.07) * 0.42;
    let remembered = mix(grey, mist * 1.6, 0.22 * density);
    var out = mix(unexplored, remembered, explored);
    out = mix(out, c, seen);
    // The mist's fringe reaches a little into the seen ground, thin and moving.
    let edge = 4.0 * seen * (1.0 - seen) * explored;
    out = mix(out, mist * 1.4, edge * density * 0.25);
    return vec4<f32>(mix(c, out, strength * dry), colour.a);
}
"#;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn validates(source: &str) {
        let module = naga::front::wgsl::parse_str(source).expect("parse");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("validate");
    }

    #[test]
    fn the_veil_shaders_validate() {
        validates(&veil_source(true));
        validates(&veil_source(false));
        assert!(veil_source(false).contains("texture_depth_2d;"));
        validates(BAKE_WGSL);
    }

    /// The veil is a function of the ground point and the clock, never of the eye: its mist
    /// sheets were read along the view ray (`veil.eye` in their sample point), so the fog slid
    /// across a tall cliff whenever the camera panned (render2-r66). The eye is read only to
    /// rebuild the pixel's own world point (the sky/water ray and the sea-plane crossing).
    #[test]
    fn the_mist_never_reads_the_eye() {
        let src = VEIL_WGSL;
        let start = src
            .find("let t = veil.eye.w;")
            .expect("the shading starts at the clock");
        let shading = &src[start..];
        let uses: Vec<&str> = shading
            .lines()
            .filter(|l| l.contains("veil.eye.xyz") || l.contains("veil.eye.y"))
            .collect();
        assert!(
            uses.is_empty(),
            "the veil's shading reads the eye: {uses:?}"
        );
    }

    #[test]
    fn the_inverse_undoes_the_view_projection() {
        let view = Mat4::look_at(
            Vec3::new(10.0, 40.0, -20.0),
            Vec3::new(30.0, 0.0, 25.0),
            Vec3::new(0.0, 1.0, 0.0),
        );
        let proj = Mat4::perspective_lh(0.9, 16.0 / 9.0, 0.5, 900.0);
        let vp = proj * view;
        let inv = invert(&vp.0).unwrap();
        let back = Mat4(inv) * vp;
        for (r, row) in back.0.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                let want = if r == c { 1.0 } else { 0.0 };
                assert!((v - want).abs() < 1e-3, "[{r}][{c}] = {v}");
            }
        }
        assert!(invert(&[[0.0; 4]; 4]).is_none());
    }

    #[test]
    fn the_spare_slots_never_touch_the_live_planes() {
        for prev in 0..SLOTS {
            for next in 0..SLOTS {
                if prev == next {
                    continue;
                }
                let (a, b) = spare_slots(prev, next);
                assert!(a != b && ![prev, next].contains(&a) && ![prev, next].contains(&b));
            }
        }
    }

    #[test]
    fn approach_moves_at_its_rate_and_stops() {
        assert!((approach(0.0, 1.0, 0.1, 2.0) - 0.2).abs() < 1e-6);
        assert_eq!(approach(0.95, 1.0, 0.1, 2.0), 1.0);
        assert_eq!(approach(1.0, 0.0, 1.0, 2.0), 0.0);
    }
}
