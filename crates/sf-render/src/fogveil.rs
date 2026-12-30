// SPDX-License-Identifier: GPL-3.0-or-later
//! The fog of war veil (FOG-01; the look is ours, the levels are the original's).
//!
//! Every frame the game hands over a [`VeilState`] with the frame it belongs to
//! (`LiveApp::fog_veil`, [`crate::GpuRenderer::set_fog_veil`]): the map's ground ([`VeilMap`]),
//! the player's lit level per cell (`sf_game::fog::FogOfWar::light_plane`, the original's `0xFF`
//! seen, `0xC0`/`0x80`/`0x40` rim, `0x3F` explored, 0 unexplored), and whether that frame's
//! camera shows the fog at all (the engine switches the fog's drawing off in the third-person,
//! scripted and dialog cameras, `0x007A5B80` -> `0x0089A40B` -> `0x008990FE`). Nothing of it is
//! shared between the app's thread and the render thread: the app is already on its next step
//! while a frame draws, so a shared cell could give a frame the next camera's veil (FOG-01).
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

/// The veil of one frame: what the app saw when it made that frame. The default draws none.
#[derive(Clone, Debug, Default)]
pub struct VeilState {
    /// The ground the fog covers; the same `Arc` for as long as the map is the same.
    pub map: Option<Arc<VeilMap>>,
    /// The player's lit level, `side * side` bytes (see the module note); a new `Arc` is a new
    /// level. `None`: the fog is off.
    pub light: Option<Arc<Vec<u8>>>,
    /// The look.
    pub look: Look,
    /// Whether this frame's camera shows the fog (off in the third-person, scripted and dialog
    /// cameras). The veil fades over `effects.veil_fade_seconds`.
    pub shown: bool,
}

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
#[derive(Debug)]
pub struct VeilMap {
    pub side: u16,
    /// Ground height per cell, in world units, row-major `side * side`.
    pub heights: Vec<f32>,
    /// The lowest of them.
    pub floor: f32,
    /// World units per cell.
    pub cell_size: f32,
    /// The height the veil treats as the **cell's own surface** for the height-aware edge: the
    /// water's surface where a lake or a sea covers the cell, the ground otherwise, row-major
    /// `side * side` (FOG-01-WATER). `None` reads the ground alone, which is what a map with no
    /// water publishes.
    pub surface: Option<Vec<f32>>,
}

impl VeilMap {
    /// The ground of a `side * side` map, heights in world units; `None` for a size that does
    /// not fit.
    pub fn new(side: u16, heights: Vec<f32>, cell_size: f32) -> Option<VeilMap> {
        Self::with_surface_opt(side, heights, None, cell_size)
    }

    /// The ground and the water's own surface over it (FOG-01-WATER): `surface` is the height a
    /// pixel at the cell is part of - a lake's or a sea's level where a water body covers it,
    /// the ground elsewhere. The veil's height-aware edge measures a pixel against this, so a
    /// lake's surface under a dark veil takes the cell's level like the ground, as the engine's
    /// fog texture does (`0x007B8C60` / `0x007B8E20` bind it on the water draws, `0x00898EC8`
    /// reads the cell's level with no term for the surface's height). `None` for a size that
    /// does not fit or a surface that is not one height per cell.
    pub fn with_surface(
        side: u16,
        heights: Vec<f32>,
        surface: Vec<f32>,
        cell_size: f32,
    ) -> Option<VeilMap> {
        if surface.len() != heights.len() {
            return None;
        }
        Self::with_surface_opt(side, heights, Some(surface), cell_size)
    }

    fn with_surface_opt(
        side: u16,
        heights: Vec<f32>,
        surface: Option<Vec<f32>>,
        cell_size: f32,
    ) -> Option<VeilMap> {
        if usize::from(side) * usize::from(side) != heights.len() || side < 2 {
            return None;
        }
        let floor = heights.iter().copied().fold(f32::INFINITY, f32::min);
        Some(VeilMap {
            side,
            floor,
            heights,
            cell_size,
            surface,
        })
    }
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
    /// The scene's distance fog, as the frame's shaders read it: the curve's a, b, c and d
    /// (FOG-01-VEIL-2).
    fog_a: [f32; 4],
    /// `x` is the curve's e, `y` is 1 while the frame has fog.
    fog_b: [f32; 4],
    /// The fog's colour, gamma-encoded as the scene shaders mix it (`apply_fog`).
    fog_colour: [f32; 4],
    /// `xyz`: the linear multiplier the frame's ground light gives the veil's own mist (1 at
    /// the golden day; FOG-01-VEIL-4). `w` unused.
    light: [f32; 4],
}

/// The scene's distance fog, which the veil lies under (FOG-01-VEIL-2). The veil takes
/// `None` in a frame without fog.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DistanceFog {
    /// The shifted curve's a, b, c and d.
    pub curve: [f32; 4],
    /// The curve's e.
    pub end: f32,
    /// The colour the scene shaders fade towards, gamma-encoded.
    pub colour: [f32; 3],
}

struct SceneTarget {
    size: (u32, u32),
    view: wgpu::TextureView,
    depth: Option<wgpu::TextureView>,
}

struct Inner {
    /// The next frame shows the veil as settled ([`FogVeilGpu::settle`]).
    settle: bool,
    /// The state of the frame being drawn ([`FogVeilGpu::set`]).
    input: VeilState,
    /// The map and the level the textures hold, kept so that a new one is told by its `Arc`.
    map_seen: Option<Arc<VeilMap>>,
    light_seen: Option<Arc<Vec<u8>>>,
    side: u32,
    levels: Vec<wgpu::TextureView>,
    level_textures: Vec<wgpu::Texture>,
    heights: Option<wgpu::TextureView>,
    prev: usize,
    next: usize,
    blend: f32,
    strength: f32,
    scene: Option<SceneTarget>,
    /// The veiled copy of the sea's mirror (FOG-01-VEIL-1), made on first use.
    mirror: Option<SceneTarget>,
    /// What the last [FogVeilGpu::prepare] wrote, for the mirror's own pass.
    last: Option<VeilUniform>,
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
    /// The same composite over the mirror's single-sample colour and depth, with its own
    /// uniform (the mirrored view).
    mirror_composite: wgpu::RenderPipeline,
    mirror_bgl: wgpu::BindGroupLayout,
    mirror_uniform: wgpu::Buffer,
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
        let composite_layout = |multisampled: bool| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
                            multisampled,
                        },
                    ),
                    layout_entry(
                        6,
                        wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    ),
                ],
            })
        };
        let composite_bgl = composite_layout(samples > 1);
        let mirror_bgl = composite_layout(false);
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
        let mirror_composite = fullscreen_pipeline(
            device,
            "sf-render fog veil mirror",
            &veil_source(false),
            &mirror_bgl,
            target_format,
        );
        let mirror_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render fog veil mirror uniform"),
            size: std::mem::size_of::<VeilUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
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
            mirror_composite,
            mirror_bgl,
            mirror_uniform,
            bake,
            bake_bgl,
            sampler,
            uniform,
            bake_uniform,
            target_format,
            samples,
            inner: Mutex::new(Inner {
                input: VeilState::default(),
                map_seen: None,
                light_seen: None,
                side: 0,
                levels: Vec::new(),
                level_textures: Vec::new(),
                heights: None,
                prev: 0,
                next: 1,
                blend: 1.0,
                strength: 0.0,
                scene: None,
                mirror: None,
                last: None,
                time: 0.0,
                settle: false,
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

    /// The veil of the frames drawn from here on, until the next call.
    pub fn set(&self, state: VeilState) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.input = state;
        }
    }

    /// Start the veil over, as a renderer built afresh does (`GpuRenderer::forget_temporal_state`):
    /// the fade's clock and strength at nothing, and the map and the light unseen, so the first
    /// frame after a warm reset draws the veil exactly as a fresh process' first frame does -
    /// from nothing, at the strength the frame's target asks for.
    pub fn forget(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.time = f32::NEG_INFINITY;
            inner.strength = 0.0;
            inner.heights = None;
            inner.map_seen = None;
            inner.light_seen = None;
            // A fresh renderer's first sight shows the veil as it stands (`prepare_inner`), and
            // that is what a warm reset's first frame must do too: the reset asks for the same
            // first-sight settle.
            inner.settle = true;
        }
    }

    /// Show the next frame's veil as settled: the latest fog light with no crossfade under way
    /// and the strength at its target (PERF-01-104). A captured frame asks for it: the
    /// crossfade rounds into 8-bit planes each time the light changes, so what a frame showed
    /// depended on which changes it had drawn.
    pub fn settle(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.settle = true;
        }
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
        fog: Option<DistanceFog>,
        ground_light: [f32; 3],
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
            fog,
            ground_light,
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
        fog: Option<DistanceFog>,
        ground_light: [f32; 3],
        uploaded: &mut usize,
    ) -> Option<VeilFrame> {
        let mut inner = self.inner.lock().ok()?;
        let VeilState {
            map,
            light,
            look,
            shown,
        } = inner.input.clone();
        if std::mem::take(&mut inner.settle) {
            // As on a first sight: the latest light with no crossfade, the strength at its target.
            inner.heights = None;
            inner.light_seen = None;
        }
        // The veil runs on the same simulated clock as the weather and the water (r47): the wall
        // clock made two runs of one scenario draw the mist at different phases and the fade at
        // different points, so `--twice` saw a level of difference over the whole frame. `sim`
        // advances with the sim tick, which a scenario pins (`set_weather_clock`).
        // The fade runs by the sim's seconds, whole: capped at a tenth of a second a frame it
        // took as many frames as ticks, so a clock that ran several ticks a frame (or a
        // fast-forward) faded later (nondet28). A fixed clock takes all of the time; the game
        // keeps the cap against a jump.
        let dt = if crate::frame_tick_budget() > 0 {
            (sim - inner.time).clamp(0.0, 120.0)
        } else {
            (sim - inner.time).clamp(0.0, 0.1)
        };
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
        // A renderer's first sight of the map (a load, or a rebuilt renderer after one) shows the
        // veil as it stands, as it does the fog below (PERF-01-104): faded in from
        // nothing, how far it had got by a given tick depended on how many frames the new
        // renderer had drawn since the hand-over. Later changes fade.
        inner.strength = if inner.heights.is_none() {
            target
        } else {
            approach(inner.strength, target, dt, 1.0 / fade_seconds())
        };
        if inner.strength <= 0.0 && target <= 0.0 {
            return None;
        }
        let same_map = inner
            .map_seen
            .as_ref()
            .is_some_and(|seen| Arc::ptr_eq(seen, &map));
        if !same_map || inner.heights.is_none() {
            let heights = Self::plane(
                device,
                side,
                wgpu::TextureFormat::Rg32Float,
                false,
                "sf-render fog veil heights",
            );
            // `r` is the cell's ground, `g` the height the height-aware edge measures a pixel
            // against (FOG-01-WATER): the water's own surface where a body covers the cell, the
            // ground otherwise. A map with no water publishes the ground in both, which is the
            // picture the edge drew before.
            let surface = map.surface.as_deref();
            let mut bytes = Vec::with_capacity(map.heights.len() * 8);
            for (i, &h) in map.heights.iter().enumerate() {
                bytes.extend_from_slice(&h.to_le_bytes());
                let s = surface
                    .and_then(|s| s.get(i).copied())
                    .filter(|s| s.is_finite())
                    .unwrap_or(h);
                bytes.extend_from_slice(&s.to_le_bytes());
            }
            write(queue, &heights, side, 8, &bytes);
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
            inner.map_seen = Some(map.clone());
            inner.light_seen = None;
            inner.side = side;
        }
        let same_light = inner
            .light_seen
            .as_ref()
            .is_some_and(|seen| Arc::ptr_eq(seen, &light));
        if !same_light {
            if inner.light_seen.is_none() {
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
            inner.light_seen = Some(light.clone());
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
        let uniform = VeilUniform {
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
            fog_a: fog.map_or([0.0; 4], |f| f.curve),
            fog_b: fog.map_or([0.0; 4], |f| [f.end, 1.0, 0.0, 0.0]),
            fog_colour: fog.map_or([0.0; 4], |f| [f.colour[0], f.colour[1], f.colour[2], 0.0]),
            light: [ground_light[0], ground_light[1], ground_light[2], 0.0],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        inner.last = Some(uniform);
        Some(VeilFrame {
            scene: inner.scene.as_ref()?.view.clone(),
            depth: inner.scene.as_ref()?.depth.clone(),
            prev: inner.levels.get(inner.prev)?.clone(),
            next: inner.levels.get(inner.next)?.clone(),
            heights: inner.heights.clone()?,
        })
    }

    /// Veil the sea's mirror (FOG-01-VEIL-1): the same pass over the mirror's `colour`
    /// and `depth` (single-sample, `size` pixels), read through the mirrored view-projection.
    /// Unprojecting a mirror pixel with it gives the point of the real ground the pixel shows,
    /// so that point gets the veil the eye sees on it. Returns the veiled copy the water samples
    /// instead, drawn inside `scissor` (x, y, width, height) where one is given; `None` leaves
    /// the mirror as it is (the matrix is singular, or nothing was prepared).
    #[allow(clippy::too_many_arguments)]
    pub fn veil_mirror(
        &self,
        frame: &VeilFrame,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        mirror_view_proj: Mat4,
        mirror_eye: Vec3,
        colour: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        size: (u32, u32),
        scissor: Option<(u32, u32, u32, u32)>,
    ) -> Option<wgpu::TextureView> {
        let mut inner = self.inner.lock().ok()?;
        let mut uniform = inner.last?;
        uniform.inv_view_proj = invert(&mirror_view_proj.0)?;
        uniform.eye = [mirror_eye.x, mirror_eye.y, mirror_eye.z, uniform.eye[3]];
        queue.write_buffer(&self.mirror_uniform, 0, bytemuck::bytes_of(&uniform));
        if inner.mirror.as_ref().is_none_or(|m| m.size != size) {
            let texture = self.colour_target(device, size, "sf-render fog veil mirror");
            inner.mirror = Some(SceneTarget {
                size,
                view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
                depth: None,
            });
        }
        let out = inner.mirror.as_ref()?.view.clone();
        let group = self.composite_group(
            device,
            &self.mirror_bgl,
            &self.mirror_uniform,
            frame,
            colour,
            depth,
        );
        let mut pass = veil_pass(encoder, "sf-render fog veil mirror", &out);
        if let Some((x, y, w, h)) = scissor {
            pass.set_scissor_rect(x, y, w, h);
        }
        pass.set_pipeline(&self.mirror_composite);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        Some(out)
    }

    /// A single-sample colour target in the frame's format that a later pass samples.
    fn colour_target(&self, device: &wgpu::Device, size: (u32, u32), label: &str) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    }

    /// The composite's bindings: `frame`'s level planes and heights, over `colour` and `depth`.
    fn composite_group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        frame: &VeilFrame,
        colour: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let entries = [
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            texture(1, &frame.prev),
            texture(2, &frame.next),
            texture(3, &frame.heights),
            texture(4, colour),
            texture(5, depth),
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            },
        ];
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render fog veil group"),
            layout,
            entries: &entries,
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
        let group = self.composite_group(
            device,
            &self.composite_bgl,
            &self.uniform,
            frame,
            &frame.scene,
            frame.depth.as_ref().unwrap_or(depth),
        );
        let mut pass = veil_pass(encoder, "sf-render fog veil", target);
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// One full-screen pass of the veil into `target`.
fn veil_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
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
    })
}

fn texture(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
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
    fog_a: vec4<f32>, // the scene's distance fog: the curve's a, b, c, d
    fog_b: vec4<f32>, // x: the curve's e, y: 1 while the frame has fog
    fog_colour: vec4<f32>, // gamma-encoded, as the scene shaders mix it
    light: vec4<f32>, // xyz: the linear ground-light multiplier of the veil's own mist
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

// The ground height under a cell position (bilinear over the cell corners; `r` of the heights
// texture).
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

// The height a pixel at a cell is part of, for the height-aware edge (FOG-01-WATER): the water's
// own surface where a lake or a sea covers the cell (`g` of the heights texture), the ground
// where none does. The engine's veil is the cell's level multiplied over the lit pixel and binds
// on the water draws as on the terrain (`0x007B8C60`, `0x007B8E20`, `0x007B8920`), with no term
// for a surface's height over its bed (`0x00898EC8` reads only the cell), so a lake is darkened
// like the ground it covers; reading the bed here made the lake's surface look like something
// standing on it and keep part of its picture.
fn surface_at(cell: vec2<f32>) -> f32 {
    let n = i32(veil.grid.x) - 1;
    let c = clamp(cell, vec2<f32>(0.0), vec2<f32>(f32(n)));
    let i = vec2<i32>(floor(c));
    let j = min(i + vec2<i32>(1), vec2<i32>(n));
    let f = c - floor(c);
    let h00 = textureLoad(heights, i, 0).g;
    let h10 = textureLoad(heights, vec2<i32>(j.x, i.y), 0).g;
    let h01 = textureLoad(heights, vec2<i32>(i.x, j.y), 0).g;
    let h11 = textureLoad(heights, j, 0).g;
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

// What the scene's distance fog leaves of a point at `dist` from the eye (the scene shaders'
// `fog_visibility`).
fn distance_seen(dist: f32) -> f32 {
    if (veil.fog_b.y < 0.5) {
        return 1.0;
    }
    let a = veil.fog_a.x;
    let b = veil.fog_a.y;
    let c = veil.fog_a.z;
    let d = veil.fog_a.w;
    var v: f32;
    if (dist < b) {
        v = 1.0 + (c - 1.0) * (dist - a) / max(b - a, 0.001);
    } else {
        v = c + (veil.fog_b.x - c) * (dist - b) / max(d - b, 0.001);
    }
    return clamp(v, 0.0, 1.0);
}

// The gamma the scene shaders mix the distance fog in (their `GAMMA`, `apply_fog`).
const FOG_GAMMA: f32 = 2.2;
fn fog_encode(colour: vec3<f32>) -> vec3<f32> {
    return pow(max(colour, vec3<f32>(0.0)), vec3<f32>(1.0 / FOG_GAMMA));
}
fn fog_decode(colour: vec3<f32>) -> vec3<f32> {
    return pow(max(colour, vec3<f32>(0.0)), vec3<f32>(FOG_GAMMA));
}

// The veiled picture with the distance fog's part put back on it.
fn through_haze(veiled: vec3<f32>, haze: vec3<f32>, v: f32) -> vec3<f32> {
    if (v >= 1.0) {
        return veiled;
    }
    return fog_decode(fog_encode(veiled) + haze);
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
    // The distance fog lies over the veil (FOG-01-VEIL-2): the engine lights the ground
    // by the level in a texture stage and fogs the result, so a pixel shows
    // veil(lit) * v + fog * (1 - v). The scene's pixel is lit * v + fog * (1 - v): the fog's
    // part comes off first, the veil acts on what is left (it scales with its input, and the
    // mist's own colour is scaled to the same share), and the fog's part goes back on. What the
    // veil hides stays hidden at every distance. Water and sky pixels (no depth) are not split.
    var v = 1.0;
    if (d < 1.0) {
        v = distance_seen(length(p - veil.eye.xyz));
    }
    var haze = vec3<f32>(0.0);
    var under = c;
    if (v < 1.0) {
        let encoded = fog_encode(c);
        haze = min(veil.fog_colour.rgb * (1.0 - v), encoded);
        under = fog_decode(encoded - haze);
    }
    // The share of a colour of the veil's own that is `v` of it in the fog's gamma space.
    let own = pow(v, FOG_GAMMA);
    if (veil.misc.x > 0.5) {
        // The original: the picture lit by the level texture (`0x0089A79C`), black where
        // unexplored, a quarter of the light where explored.
        // The engine multiplied in gamma space: in linear light the level is raised to 2.2, so
        // explored ground keeps a quarter of its displayed brightness.
        let l = level_uv((cell + vec2<f32>(0.5)) / side);
        let k = select(l, pow(l, 2.2), veil.misc.y > 0.5);
        return vec4<f32>(mix(c, through_haze(under * k, haze, v), strength * dry), colour.a);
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
    // a little before the ground does, so the edge reads as a layer, not a decal. The measure is
    // the cell's own surface (FOG-01-WATER): the water's level where a body covers it, so a lake
    // is fogged like the ground it covers, never as something standing on its bed.
    let g = surface_at(cell);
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
    // Our mist is the veil's own colour: the original's fog is a multiplier on the lit picture
    // only (0x0089A79C -> 0x00891E10; unseen ground is level 0, black, explored a quarter of
    // the lit ground; nothing of it is lit by itself, FOG-01-VEIL-4). It follows the frame's
    // ground light (`veil.light`, 1 at the golden day): dark at night, no glow over unseen
    // ground while the ground beside it is dark.
    let mist_light = veil.light.rgb;
    let void_tone = vec3<f32>(0.0035, 0.0045, 0.0085) * mist_light;
    let mist_tone = vec3<f32>(0.058, 0.066, 0.086) * mist_light;
    let base = mix(mist_tone * 0.32, void_tone, deep_in);
    let mist = (base + mist_tone * density * (0.95 - 0.55 * deep_in)) * own;
    let luma = dot(under, vec3<f32>(0.2126, 0.7152, 0.0722));
    // Unexplored: the mist, the ground's shape barely showing through near the known ground.
    let unexplored = mist + vec3<f32>(luma) * 0.035 * (1.0 - deep_in);
    // Explored: desaturated, darkened, cooled, a thin mist drifting over it.
    let grey = mix(vec3<f32>(luma), under, 0.25) * vec3<f32>(0.88, 0.95, 1.07) * 0.42;
    let remembered = mix(grey, mist * 1.6, 0.22 * density);
    var out = mix(unexplored, remembered, explored);
    out = mix(out, under, seen);
    // The mist's fringe reaches a little into the seen ground, thin and moving.
    let edge = 4.0 * seen * (1.0 - seen) * explored;
    out = mix(out, mist * 1.4, edge * density * 0.25);
    return vec4<f32>(mix(c, through_haze(out, haze, v), strength * dry), colour.a);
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

    /// FOG-01-WATER: a water pixel takes its cell's level like the ground. The engine's veil is
    /// the cell's level multiplied over the lit pixel and its fog texture is bound on the water
    /// draws as on the terrain (0x007B8C60, 0x007B8E20, 0x007B8920); its level read
    /// (0x00898EC8) has no term for a surface's height over its bed. Our height-aware edge (ours,
    /// not the engine's) measured a pixel against the ground, so a lake five units over its bed
    /// read as something standing there and kept part of its picture. It now measures against
    /// the cell's own surface: the water's level where a body covers it.
    #[test]
    fn the_height_aware_edge_measures_a_water_surface_against_its_own_level() {
        let edge = concat!("let g = surface", "_at(cell);");
        assert!(
            VEIL_WGSL.contains(edge),
            "the height-aware edge must read the cell's own surface"
        );
        let channel = concat!("textureLoad(heights, i, 0)", ".g;");
        assert!(
            VEIL_WGSL.contains(channel),
            "the surface is the heights texture's second channel"
        );
        // The ground stays measured for the ocean body's shoreline band and for a map with no
        // water, and the mist's dip reads the ground.
        let ground = concat!("let g = ground", "(cell);");
        assert!(VEIL_WGSL.contains(ground));
        let dip = concat!("0.25 * (ground", "(cell");
        assert!(VEIL_WGSL.contains(dip));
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

    /// The shader's split of FOG-01-VEIL-2, on the CPU: `scene` is a linear pixel,
    /// `veil` the veil on a linear picture, given the share its own colours are scaled by.
    fn under_the_haze(
        scene: [f32; 3],
        fog: [f32; 3],
        v: f32,
        veil: impl Fn([f32; 3], f32) -> [f32; 3],
    ) -> [f32; 3] {
        let mut haze = [0.0f32; 3];
        let mut under = scene;
        for i in 0..3 {
            if v < 1.0 {
                let encoded = scene[i].powf(1.0 / 2.2);
                haze[i] = (fog[i] * (1.0 - v)).min(encoded);
                under[i] = (encoded - haze[i]).max(0.0).powf(2.2);
            }
        }
        let veiled = veil(under, v.powf(2.2));
        [0, 1, 2].map(|i| (veiled[i].max(0.0).powf(1.0 / 2.2) + haze[i]).powf(2.2))
    }

    /// The veil lies under the distance fog: a pixel shows `veil(lit) * v + fog * (1 - v)` in
    /// the fog's gamma space, at full, half and no visibility. Unexplored ground shows nothing
    /// of its texture at any of them.
    #[test]
    fn the_veil_lies_under_the_distance_fog() {
        let fog = [0.7f32, 0.75, 0.9];
        let mist = [0.004f32, 0.0055, 0.01];
        let enc = |x: f32| x.powf(1.0 / 2.2);
        // The scene shaders' `apply_fog` on a linear lit colour.
        let fogged = |lit: [f32; 3], v: f32| {
            [0, 1, 2].map(|i| (fog[i] + (enc(lit[i]) - fog[i]) * v).powf(2.2))
        };
        // Modern unexplored deep in: the mist alone. Original unexplored: black. Explored.
        let unexplored = |_: [f32; 3], own: f32| mist.map(|m| m * own);
        let black = |_: [f32; 3], _: f32| [0.0; 3];
        let explored = |c: [f32; 3], own: f32| {
            let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let tone = [0.88f32, 0.95, 1.07];
            [0, 1, 2].map(|i| {
                let grey = (luma + (c[i] - luma) * 0.25) * tone[i] * 0.42;
                grey + (mist[i] * own * 1.6 - grey) * 0.1
            })
        };
        type Veil<'a> = &'a dyn Fn([f32; 3], f32) -> [f32; 3];
        let veils: [Veil<'_>; 3] = [&unexplored, &black, &explored];
        for v in [1.0f32, 0.5, 0.0] {
            for (n, veil) in veils.iter().enumerate() {
                let mut shown_of = Vec::new();
                for lit in [[0.30f32, 0.25, 0.10], [0.02, 0.40, 0.05]] {
                    let shown = under_the_haze(fogged(lit, v), fog, v, veil);
                    let want = veil(lit, 1.0);
                    for i in 0..3 {
                        let want = enc(want[i]) * v + fog[i] * (1.0 - v);
                        assert!(
                            (enc(shown[i]) - want).abs() < 2e-3,
                            "veil {n} v {v} channel {i}: {} want {want}",
                            enc(shown[i])
                        );
                    }
                    shown_of.push(shown);
                }
                if n < 2 {
                    for (a, b) in shown_of[0].iter().zip(&shown_of[1]) {
                        assert!(
                            (enc(*a) - enc(*b)).abs() < 2e-3,
                            "veil {n} v {v}: the ground's texture shows"
                        );
                    }
                }
            }
        }
        // The shader does the same, in the scene shaders' gamma.
        assert!(VEIL_WGSL.contains("haze = min(veil.fog_colour.rgb * (1.0 - v), encoded);"));
        assert!(VEIL_WGSL.contains("(0.95 - 0.55 * deep_in)) * own;"));
        assert!(VEIL_WGSL.contains("const FOG_GAMMA: f32 = 2.2;"));
        assert!(crate::shaders::COMMON_WGSL.contains("const GAMMA: f32 = 2.2;"));
    }

    /// FOG-01-VEIL-4: the original's fog is a multiplier on the lit picture only (0x0089A79C,
    /// 0x00891E10: unseen ground is level 0, black, explored a quarter of the lit ground; the
    /// fog has no light of its own). Our mist is our look: it takes the frame's ground light
    /// (`veil.light`), so it is dark at night and unchanged at the golden day, while the
    /// explored and seen ground (the lit scene pixel) stays the scene's own.
    #[test]
    fn the_mist_follows_the_scene_light() {
        assert!(VEIL_WGSL.contains(
            "light: vec4<f32>, // xyz: the linear ground-light multiplier of the veil's own mist"
        ));
        assert!(VEIL_WGSL.contains("let mist_light = veil.light.rgb;"));
        assert!(VEIL_WGSL.contains("vec3<f32>(0.058, 0.066, 0.086) * mist_light;"));
        assert!(VEIL_WGSL.contains("vec3<f32>(0.0035, 0.0045, 0.0085) * mist_light;"));
        assert!(!VEIL_WGSL.contains("under * mist_light"));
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
