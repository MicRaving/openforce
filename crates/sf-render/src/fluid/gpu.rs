// SPDX-License-Identifier: GPL-3.0-or-later
//! The fluid water's GPU side (RENDER-01-15): the compute passes that move the water every
//! frame, and the two pipelines that draw it (the sea's grid, the lakes' cells).
//!
//! Per frame the renderer calls [`FluidGpu::prepare`] (the clock, the camera, the figures in
//! view: the uniform, the disturbances and the plan of passes), [`FluidGpu::encode`] (the ocean
//! tiles, the window's shift, the simulation's fixed steps, the surface) before its render
//! passes, and draws the water after the opaque pass, sampling that pass's resolved colour
//! ([`FluidGpu::render_group`]) for the refraction.

use super::{
    ocean_spectrum, Interaction, SeaGrid, SeaLook, SimWindow, Splash, WaterDrive, WaterField,
    CASCADE_TILES, CHOPPINESS, LAKE_CHOP, LAKE_SHORE_SHARE, MAX_DISTURBANCES, MINI_RIPPLE_SLOPE,
    NEAR_WATER_FAR, OCEAN_TEXELS, RIPPLE_SPEED, SEA_GRID, SHORE_WAVE, SIM_MAX_STEPS, SIM_STEP,
    SIM_TEXEL, SIM_TEXELS, WAVES_PER_CASCADE, WIND_RIPPLE_FREQUENCY,
};
use crate::environment::{
    linear_texture, repeat_sampler, WaterPipelineParts, RIPPLE_STRENGTH, WATER_F0, WATER_HAZE,
};
use crate::lighting::SceneLight;
use crate::math::Vec3;
use crate::scene::Scene;
use crate::water::{WaterLayer, LAKE_LAYERS, LAKE_WAVES, LAYER_TILE, OCEAN_LAYERS};
use std::num::NonZeroU64;
use std::sync::Mutex;

/// Texels a side of the caustics' and foam's pattern tile.
const PATTERN_TEXELS: u32 = 256;
/// The seed the ocean's waves are drawn with (ours).
const OCEAN_SEED: u64 = 0x5EA5_1DE5;
/// Absorption per world unit (red, green, blue) of the sea and the lakes (ours: red goes
/// first; Greyfell's largest lake, 2.2 units deep on average, lets about a quarter of its bottom
/// through, near `Lake.Water`'s alpha 200).
const SEA_ABSORB: [f32; 3] = [0.9, 0.42, 0.3];
const LAKE_ABSORB: [f32; 3] = [0.75, 0.5, 0.35];
/// The base reflectance with the refraction on (ours: the bottom shows through more than the
/// flat water's calibrated 0.36 allowed).
const FLUID_F0: f32 = 0.42;
/// The original's normal maps' strength as the finest detail (ours: RENDER-01-23's calm water;
/// 0.5 after vis-l5 read as too intense, so the surface keeps a fine texture, not a chop).
const DETAIL_STRENGTH: f32 = 0.2;
/// The caustics' strength and the foam's (ours).
const CAUSTICS: f32 = 0.7;
const FOAM: f32 = 0.85;
/// The share of its chroma the water's body keeps at night (ours, RENDER-01-13: the script's
/// colour is by day; at night the body greys out, the sky reflection carries the blue).
const WATER_NIGHT_CHROMA: f32 = 0.35;
/// How far ahead of the eye, towards its target, the sea grid is centred (share, cap in units).
const GRID_LEAD: (f32, f32) = (0.6, 60.0);
/// The planar reflection's distortion: how many world units of the reflected ray's tilt the
/// mirror sample is displaced by (ours, RENDER-01-26). It is projected through the camera, so the
/// wobble follows the view instead of sliding the picture by a share of the screen; the old
/// 0.035-of-the-screen shift moved the mirror by up to tens of pixels and broke its alignment
/// with the bank. Raised from 1.6 on the owner's round-33 finding ("more distortion of the
/// reflection"), with the wind train's own slope added to the wobble's normal.
pub const REFLECTION_DISTORTION: f32 = 2.6;

/// The greatest slope the mirror lookup's own normal can have this frame (PERF-01-WATER-16).
///
/// `fs_water` bends the mirror's lookup by `wobble * 0.55`, where `wobble` sums three slope
/// terms: the detail maps' `tilt`, the lake train's swell (`in.swell`) and the topdown mini
/// ripples - each divided and fazed by terms no larger than 1 (`far_calm`, the pixel
/// footprint's fade, the shore's wetness, the distance's easing). The terms' own magnitudes are
/// the shader's: a normal map texel's `xy` is in -1..1 (three samples, the third at half
/// weight), the detail's strength is `tone.y`, the train is `Lake.Water:SetWaves`' density and
/// amplitude times the drive's, the mini ripples are their two waves' amplitudes times their
/// wave numbers. This is an upper bound for the whole surface, so it never limits what the
/// shipped water draws; it is what lets the mirror pass be scissored to the water's reach
/// ([`mirror_displacement_bound`]).
pub fn mirror_slope_bound(drive: &WaterDrive) -> f32 {
    // |n1.xy * keep_a + n2.xy * keep_b + n3.xy * 0.5 * keep_c| <= 2.5 (the keeps, the detail's
    // distance fade and the lake's share no larger than 1, `detail <= tone.y`).
    let detail = DETAIL_STRENGTH * RIPPLE_STRENGTH;
    let tilt = (1.0 + 1.0 + 0.5) * detail * drive.detail.max(0.0);
    // The lake's train: `a * d * (0.6 cos(wd) + 0.4 cos(wd2))`, both directions unit, so
    // |swell| <= a * d.
    let swell = LAKE_WAVES[0] * WIND_RIPPLE_FREQUENCY * LAKE_WAVES[1] * drive.train.max(0.0);
    let mini = MINI_RIPPLE_SLOPE * drive.mini.max(0.0);
    0.55 * (tilt + 0.9 * (swell + mini))
}

/// How far the mirror's lookup can be carried from the water's own screen position, as a share
/// of the reflection's reach (PERF-01-WATER-16).
///
/// The shader's normal for the lookup is `normalize(s, 1)` for the surface's slope vector `s`,
/// and the carry is `reflect(-v, n) - reflect(-v, up)` for the unit eye ray `v`:
/// `2[(v.n) n - (v.up) up]`, whose length is `2 sin(theta) <= 2 |s| / sqrt(1 + |s|^2)` for
/// every `v` (the difference of two unit reflected rays; `theta` is the normal's tilt). The old
/// bound `2` is the limit for a 90-degree slope; the shipped water's is about a quarter of it.
/// The shader clamps its carry here as well (`mirror_point`), so the scissor and the lookup
/// cannot disagree.
pub fn mirror_displacement_bound(drive: &WaterDrive) -> f32 {
    let s = mirror_slope_bound(drive);
    2.0 * s / (1.0 + s * s).sqrt()
}
/// The reflection target's size relative to the frame (ours, RENDER-01-26: full resolution). The
/// half-resolution target of RENDER-01-23 made thin foliage and fence rails alias into blocks and
/// flicker in and out from frame to frame.
pub const REFLECTION_SCALE: u32 = 1;
/// The reflection target's divisor of the frame size: [`REFLECTION_SCALE`], or the value of
/// `OPENFORCE_MIRROR_SCALE` (1 or 2) for the round-45 measurements.
pub fn reflection_scale() -> u32 {
    static SCALE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let from_env = *SCALE.get_or_init(|| {
        std::env::var("OPENFORCE_MIRROR_SCALE")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .map_or(REFLECTION_SCALE, |v| v.clamp(1, 4))
    });
    // The player's option row (Graphic.MirrorHalf) asks for half size; the env value wins.
    if from_env == REFLECTION_SCALE && MIRROR_HALF.load(std::sync::atomic::Ordering::Relaxed) {
        2
    } else {
        from_env
    }
}

static MIRROR_HALF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The options row for half-size water reflections (off by default: full size, RENDER-01-26).
pub fn set_mirror_half(on: bool) {
    MIRROR_HALF.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The half-size mirror the row set (the probe reads it: the row acts from the next start).
pub fn mirror_half() -> bool {
    MIRROR_HALF.load(std::sync::atomic::Ordering::Relaxed)
}

/// The mirror camera's guard band (ours, round 45): the planar pass draws this many times the
/// frame's field of view across and up, at the frame's own pixel density, so a ripple-bent lookup
/// near the frame's edge still finds the environment instead of the clamped border texel (the
/// reflection used to thin out at the edges, worst in the low RPG camera). The shader reads the
/// same number (`near_water_wgsl`).
pub const MIRROR_GUARD: f32 = 1.15;
/// The guard band in use: [`MIRROR_GUARD`], or `OPENFORCE_MIRROR_GUARD` (1.0..2.0) for the
/// round-45 measurements.
pub fn mirror_guard() -> f32 {
    static GUARD: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *GUARD.get_or_init(|| {
        std::env::var("OPENFORCE_MIRROR_GUARD")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .map_or(MIRROR_GUARD, |v| v.clamp(1.0, 2.0))
    })
}

/// The debug view `OPENFORCE_WATER_DEBUG` asks for (1 the foam's sources, 2 the field, 3 the
/// planar mirror's own content, 4 its mix weight, 5 its lookup and plane, 23 the lake's second
/// pass off, 24 the second pass painted flat red), 0 none.
fn debug_view() -> f32 {
    static VIEW: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *VIEW.get_or_init(|| {
        std::env::var("OPENFORCE_WATER_DEBUG")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(0.0)
    })
}

/// The fluid's frame as the shaders' `Fluid` (`wgsl::FLUID_COMMON`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FluidUniform {
    pub window: [f32; 4],
    pub step: [f32; 4],
    pub cascade: [f32; 4],
    pub grid: [f32; 4],
    pub grid2: [f32; 4],
    pub shore: [f32; 4],
    pub look: [f32; 4],
    pub sea_absorb: [f32; 4],
    pub lake_absorb: [f32; 4],
    pub tone: [f32; 4],
    pub layers_sea: [f32; 4],
    pub layers_lake: [f32; 4],
    pub sizes: [f32; 4],
    pub map: [f32; 4],
    pub lake_waves: [f32; 4],
    pub wind: [f32; 4],
    /// (the planar reflection's plane height, whether it exists, its screen distortion, whether
    /// the opaque depth was resolved for the soft shoreline; ours, RENDER-01-23).
    pub reflection: [f32; 4],
    /// (the sea's look 0 calm / 1 swell / 2 magic / 3 flash, the lightning flash 0..1, the
    /// sea fog's scale over the land's curve — the weather's `oceanfog` against the land's
    /// reach (RENDER-03-14), the director's sea state over the swell (RENDER-03-18); ours,
    /// RENDER-01-26).
    pub sea: [f32; 4],
    /// (the camera's near and far clip, -, -): the water turns the resolved depth back to eye
    /// distance with them.
    pub depth_range: [f32; 4],
    /// The baked swell turned to the resolved wind (ours, round 39 I7): the rotation's cosine
    /// and sine from the baked spectrum's wind to the resolved one, and the pivot it turns
    /// about (the map's centre); `(1, 0)` reads the tiles as baked.
    pub align: [f32; 4],
    /// (the fine detail maps' strength, the topdown mini ripples' strength, -, -): the
    /// director's calm-water factors (round 39 I7).
    pub calm: [f32; 4],
}

/// What one frame's water is prepared from.
pub struct FluidView<'a> {
    /// The water's clock, seconds.
    pub seconds: f32,
    pub light: &'a SceneLight,
    pub eye: Vec3,
    pub target: Vec3,
    pub width: u32,
    pub height: u32,
    /// The camera's clip range, for the resolved depth.
    pub near: f32,
    pub far: f32,
    /// The plane a planar reflection mirrors (ours, RENDER-01-23), when it is drawn.
    pub reflection_level: Option<f32>,
    /// The figures' nodes and positions (renderer space).
    pub figures: &'a [(usize, Vec3)],
    /// The environment director's water drive (RENDER-03-18): the wind and the surface's
    /// factors.
    pub drive: super::WaterDrive,
}

/// The passes the next [`FluidGpu::encode`] runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Plan {
    shift: Option<[i32; 2]>,
    steps: u32,
}

/// The simulation's bookkeeping between frames.
#[derive(Debug, Default)]
struct FluidState {
    interaction: Interaction,
    window: Option<SimWindow>,
    last_time: Option<f32>,
    pending: f32,
    /// Which state texture holds the present state.
    current: usize,
    plan: Plan,
}

/// What the water's cached bind group was built from: the frame copy's size, the mirror
/// target's own size (`None` without a mirror this frame). The mirror target is rebuilt when its
/// size changes at an unchanged frame size (the `Graphic.Reflections` level in the options), so
/// a key of the frame size alone kept the water sampling the old, frozen picture. The mirror's
/// own identity (`mirror_id`: which texture the frame reads, 0 without one) is part of it: a
/// mirror target rebuilt at the same size, or the veiled copy of the sea's mirror taking the
/// raw one's place, is another texture, and the group built over the old one samples a picture
/// nothing draws any more (looks27b: the lakes lost their reflection).
type RenderGroupKey = ((u32, u32), Option<(u32, u32)>, u64);

fn render_group_key(
    frame: Option<(u32, u32)>,
    mirror: Option<(u32, u32)>,
    mirror_id: u64,
) -> RenderGroupKey {
    (frame.unwrap_or((0, 0)), mirror, mirror_id)
}

/// The depth-resolve pass: the multisampled opaque depth read back as one linear eye distance per
/// pixel, for the water's soft shoreline (ours, RENDER-01-23).
struct DepthResolve {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    /// The single-sample frame's pipeline and layout (lane clouds-r46).
    single_pipeline: wgpu::RenderPipeline,
    single_layout: wgpu::BindGroupLayout,
}

/// The fluid water's GPU resources and pipelines.
pub struct FluidGpu {
    sea_pipeline: wgpu::RenderPipeline,
    lake_pipeline: wgpu::RenderPipeline,
    /// The lake's second draw pass (RENDER-01-67): the same lake pipeline, drawing
    /// over its own depth without writing it.
    lake_second_pipeline: wgpu::RenderPipeline,
    /// A **sea** body drawn at its own surface (`Material::water_level`, SF2-RENDER-WATER):
    /// the submesh's own vertices in the sea's look, no camera-following grid.
    sea_body_pipeline: wgpu::RenderPipeline,
    render_layout: wgpu::BindGroupLayout,
    render_group: Mutex<Option<(RenderGroupKey, wgpu::BindGroup)>>,
    uniform: wgpu::Buffer,
    views: RenderViews,
    depth_resolve: DepthResolve,
    ocean_pipeline: wgpu::ComputePipeline,
    shift_pipeline: wgpu::ComputePipeline,
    step_pipeline: wgpu::ComputePipeline,
    surface_pipeline: wgpu::ComputePipeline,
    patterns_pipeline: wgpu::ComputePipeline,
    /// The ocean's and the patterns' group, and the simulation's `[state 0 -> state 1,
    /// state 1 -> state 0]`.
    ocean_group: wgpu::BindGroup,
    compute_groups: [wgpu::BindGroup; 2],
    pokes: wgpu::Buffer,
    sea_vertices: wgpu::Buffer,
    sea_indices: wgpu::Buffer,
    sea_index_count: u32,
    field: Option<WaterField>,
    refraction: bool,
    /// The direction of the wind the ocean spectrum was solved for (unit, `(x, z)`).
    baked_wind: [f32; 2],
    /// Whether the scene has any water to move and draw.
    present: bool,
    /// The sea's look (ours, RENDER-01-26): calm unless a scenario step asks for a wild study.
    sea_look: SeaLook,
    /// The wild study's lightning flash, 0..1.
    sea_flash: f32,
    /// The mirror plane the last frame chose (ours, RENDER-01-26): the hysteresis anchor
    /// ([`plane_with_hysteresis`](super::plane_with_hysteresis) in this method's calls).
    mirror_plane: Mutex<Option<f32>>,
    state: Mutex<FluidState>,
    _textures: Vec<wgpu::Texture>,
}

/// The views the render group binds, kept to rebuild it when the scene colour changes.
struct RenderViews {
    detail: [wgpu::TextureView; 2],
    wrap: wgpu::Sampler,
    edge: wgpu::Sampler,
    field_a: wgpu::TextureView,
    field_b: wgpu::TextureView,
    ocean_a: wgpu::TextureView,
    ocean_b: wgpu::TextureView,
    surface: wgpu::TextureView,
    patterns: wgpu::TextureView,
    blank: wgpu::TextureView,
    blank_depth: wgpu::TextureView,
    /// The original lakes' bump frames (lane classic-r39, C8).
    lake_frames: wgpu::TextureView,
}

fn entry(
    binding: u32,
    ty: wgpu::BindingType,
    stages: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stages,
        ty,
        count: None,
    }
}

fn sampled(filterable: bool, dim: wgpu::TextureViewDimension) -> wgpu::BindingType {
    wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable },
        view_dimension: dim,
        multisampled: false,
    }
}

fn storage(format: wgpu::TextureFormat, dim: wgpu::TextureViewDimension) -> wgpu::BindingType {
    wgpu::BindingType::StorageTexture {
        access: wgpu::StorageTextureAccess::WriteOnly,
        format,
        view_dimension: dim,
    }
}

fn buffer(ty: wgpu::BufferBindingType, size: u64) -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty,
        has_dynamic_offset: false,
        min_binding_size: NonZeroU64::new(size),
    }
}

/// A texture of `format`, `width x height x layers`, written by compute and sampled.
fn work_texture(
    device: &wgpu::Device,
    label: &str,
    format: wgpu::TextureFormat,
    side: u32,
    layers: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

/// A data texture uploaded once.
fn data_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    format: wgpu::TextureFormat,
    side: u32,
    bytes: &[u8],
    texel_bytes: u32,
) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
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
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(side * texel_bytes),
            rows_per_image: Some(side),
        },
        wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
    );
    texture
}

fn array_view(t: &wgpu::Texture) -> wgpu::TextureView {
    t.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

fn plain_view(t: &wgpu::Texture) -> wgpu::TextureView {
    t.create_view(&wgpu::TextureViewDescriptor::default())
}

impl FluidGpu {
    /// Build the water's resources from the scene: the field (terrain heights, lake levels,
    /// shore distance), the ocean's waves, the simulation's textures and the pipelines.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        parts: &WaterPipelineParts<'_>,
        scene: &Scene,
    ) -> FluidGpu {
        let present = scene
            .materials
            .iter()
            .any(|m| matches!(m.shading, crate::scene::Shading::Water(_)));
        let sea_level = super::sea_level();
        let field = if present {
            WaterField::from_scene(scene, sea_level)
        } else {
            None
        };
        let vf = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let cs = wgpu::ShaderStages::COMPUTE;
        let d2 = wgpu::TextureViewDimension::D2;
        let arr = wgpu::TextureViewDimension::D2Array;
        let uniform_size = std::mem::size_of::<FluidUniform>() as u64;

        // The field.
        let (field_a, field_b) = match &field {
            Some(f) => (
                data_texture(
                    device,
                    queue,
                    "sf-render fluid field a",
                    wgpu::TextureFormat::Rgba32Float,
                    f.side as u32,
                    bytemuck::cast_slice(&f.level_texels()),
                    16,
                ),
                data_texture(
                    device,
                    queue,
                    "sf-render fluid field b",
                    wgpu::TextureFormat::Rgba16Float,
                    f.side as u32,
                    bytemuck::cast_slice(&f.shore_texels()),
                    8,
                ),
            ),
            None => (
                data_texture(
                    device,
                    queue,
                    "sf-render fluid field a",
                    wgpu::TextureFormat::Rgba32Float,
                    1,
                    bytemuck::cast_slice(&[-1000.0f32, sea_level, 0.0, 0.0]),
                    16,
                ),
                data_texture(
                    device,
                    queue,
                    "sf-render fluid field b",
                    wgpu::TextureFormat::Rgba16Float,
                    1,
                    bytemuck::cast_slice(&[0u16; 4]),
                    8,
                ),
            ),
        };
        // The waves and the simulation's textures (small when there is no water).
        let wind = crate::environment::wind();
        let spectrum = ocean_spectrum(wind, OCEAN_SEED);
        let mut wave_data: Vec<[f32; 4]> = Vec::with_capacity(2 * WAVES_PER_CASCADE);
        for tile in &spectrum {
            for w in tile {
                wave_data.push([w.k[0], w.k[1], w.amplitude, w.phase]);
            }
        }
        let waves = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render fluid waves"),
            size: (wave_data.len().max(1) * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&waves, 0, bytemuck::cast_slice(&wave_data));
        let pokes = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render fluid disturbances"),
            size: (MAX_DISTURBANCES * 32) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (ocean_side, sim_side) = if present {
            (OCEAN_TEXELS, SIM_TEXELS)
        } else {
            (8, 8)
        };
        let ocean_a = work_texture(
            device,
            "sf-render ocean a",
            wgpu::TextureFormat::Rgba16Float,
            ocean_side,
            2,
        );
        let ocean_b = work_texture(
            device,
            "sf-render ocean b",
            wgpu::TextureFormat::Rgba16Float,
            ocean_side,
            2,
        );
        let states = [
            work_texture(
                device,
                "sf-render ripples 0",
                wgpu::TextureFormat::Rgba32Float,
                sim_side,
                1,
            ),
            work_texture(
                device,
                "sf-render ripples 1",
                wgpu::TextureFormat::Rgba32Float,
                sim_side,
                1,
            ),
        ];
        let surface = work_texture(
            device,
            "sf-render ripple surface",
            wgpu::TextureFormat::Rgba16Float,
            sim_side,
            1,
        );
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render fluid"),
            size: uniform_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // The compute side: the ocean's and the patterns' passes, and the simulation's (each
        // within the default four storage textures a stage).
        let ocean_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render fluid ocean layout"),
            entries: &[
                entry(
                    0,
                    buffer(wgpu::BufferBindingType::Uniform, uniform_size),
                    cs,
                ),
                entry(
                    1,
                    buffer(wgpu::BufferBindingType::Storage { read_only: true }, 16),
                    cs,
                ),
                entry(2, storage(wgpu::TextureFormat::Rgba16Float, arr), cs),
                entry(3, storage(wgpu::TextureFormat::Rgba16Float, arr), cs),
                entry(9, storage(wgpu::TextureFormat::Rgba16Float, d2), cs),
            ],
        });
        let sim_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render fluid simulation layout"),
            entries: &[
                entry(
                    0,
                    buffer(wgpu::BufferBindingType::Uniform, uniform_size),
                    cs,
                ),
                entry(4, sampled(false, d2), cs),
                entry(5, storage(wgpu::TextureFormat::Rgba32Float, d2), cs),
                entry(6, sampled(false, d2), cs),
                entry(
                    7,
                    buffer(wgpu::BufferBindingType::Storage { read_only: true }, 16),
                    cs,
                ),
                entry(8, storage(wgpu::TextureFormat::Rgba16Float, d2), cs),
            ],
        });
        let ocean_a_view = array_view(&ocean_a);
        let ocean_b_view = array_view(&ocean_b);
        let [state_a, state_b] = [plain_view(&states[0]), plain_view(&states[1])];
        let surface_view = plain_view(&surface);
        let patterns = work_texture(
            device,
            "sf-render water patterns",
            wgpu::TextureFormat::Rgba16Float,
            if present { PATTERN_TEXELS } else { 8 },
            1,
        );
        let patterns_view = plain_view(&patterns);
        let field_a_view = plain_view(&field_a);
        let field_b_view = plain_view(&field_b);
        let ocean_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render fluid ocean"),
            layout: &ocean_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: waves.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&ocean_a_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&ocean_b_view),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&patterns_view),
                },
            ],
        });
        let compute_group = |from: &wgpu::TextureView, to: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sf-render fluid simulation"),
                layout: &sim_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(from),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(to),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(&field_a_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: pokes.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(&surface_view),
                    },
                ],
            })
        };
        let compute_groups = [
            compute_group(&state_a, &state_b),
            compute_group(&state_b, &state_a),
        ];
        let compute_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render fluid compute"),
            source: wgpu::ShaderSource::Wgsl(super::wgsl::compute_source().into()),
        });
        let pipeline_layout_of = |layout: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("sf-render fluid compute pipeline layout"),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            })
        };
        let ocean_pipeline_layout = pipeline_layout_of(&ocean_layout);
        let sim_pipeline_layout = pipeline_layout_of(&sim_layout);
        let compute = |entry_point: &str, layout: &wgpu::PipelineLayout| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry_point),
                layout: Some(layout),
                module: &compute_shader,
                entry_point: Some(entry_point),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };

        // The render side.
        let render_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render fluid render layout"),
            entries: &[
                entry(
                    0,
                    buffer(wgpu::BufferBindingType::Uniform, uniform_size),
                    vf,
                ),
                entry(1, sampled(true, d2), vf),
                entry(2, sampled(true, d2), vf),
                entry(
                    3,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    vf,
                ),
                entry(4, sampled(false, d2), vf),
                entry(5, sampled(true, d2), vf),
                entry(
                    6,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    vf,
                ),
                entry(7, sampled(true, arr), vf),
                entry(8, sampled(true, arr), vf),
                entry(9, sampled(true, d2), vf),
                entry(10, sampled(true, d2), vf),
                entry(11, sampled(true, d2), vf),
                // The water's planar reflection (RENDER-01-23) and the opaque pass's depth
                // resolved to one linear eye distance (the soft shoreline).
                entry(12, sampled(true, d2), vf),
                entry(13, sampled(false, d2), vf),
                // The original lakes' bump frames (lane classic-r39, C8).
                entry(14, sampled(true, d2), vf),
            ],
        });
        let env = scene.environment.as_ref();
        let flat = [128, 128, 255, 255];
        let detail_a = linear_texture(
            device,
            queue,
            "sf-render water normal 1",
            env.and_then(|e| e.water_normals[0].as_ref()),
            flat,
        );
        let detail_b = linear_texture(
            device,
            queue,
            "sf-render water normal 2",
            env.and_then(|e| e.water_normals[1].as_ref()),
            flat,
        );
        let lake_frames = linear_texture(
            device,
            queue,
            "sf-render original lake frames",
            env.and_then(|e| e.lake_frames.as_ref()),
            flat,
        );
        let blank = data_texture(
            device,
            queue,
            "sf-render fluid blank",
            wgpu::TextureFormat::Rgba8Unorm,
            1,
            &[0, 0, 0, 255],
            4,
        );
        let blank_depth = data_texture(
            device,
            queue,
            "sf-render fluid blank depth",
            wgpu::TextureFormat::R32Float,
            1,
            bytemuck::cast_slice(&[1000.0f32]),
            4,
        );
        // The depth resolve: a full-screen triangle reading the multisampled depth and writing
        // the linear eye distance the water's shoreline fade needs.
        let depth_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render water depth resolve"),
            source: wgpu::ShaderSource::Wgsl(super::wgsl::depth_source().into()),
        });
        let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render water depth layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: d2,
                        multisampled: true,
                    },
                    count: None,
                },
                entry(
                    1,
                    buffer(wgpu::BufferBindingType::Uniform, 16),
                    wgpu::ShaderStages::FRAGMENT,
                ),
            ],
        });
        let depth_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render water depth range"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let depth_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render water depth resolve"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("sf-render water depth pipeline layout"),
                    bind_group_layouts: &[Some(&depth_layout)],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &depth_shader,
                entry_point: Some("vs_depth"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &depth_shader,
                entry_point: Some("fs_depth"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R32Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        // The single-sample frame's resolve (lane clouds-r46): the clouds' march reads a linear
        // distance, and a frame without multisampling has a plain depth to resolve.
        let single_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render water depth resolve (single)"),
            source: wgpu::ShaderSource::Wgsl(super::wgsl::depth_source_single().into()),
        });
        let single_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render water depth layout (single)"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: d2,
                        multisampled: false,
                    },
                    count: None,
                },
                entry(
                    1,
                    buffer(wgpu::BufferBindingType::Uniform, 16),
                    wgpu::ShaderStages::FRAGMENT,
                ),
            ],
        });
        let single_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render water depth resolve (single)"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("sf-render water depth pipeline layout (single)"),
                    bind_group_layouts: &[Some(&single_layout)],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &single_shader,
                entry_point: Some("vs_depth"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &single_shader,
                entry_point: Some("fs_depth"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R32Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let edge = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render fluid edge sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let render_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render water shader"),
            source: wgpu::ShaderSource::Wgsl(super::wgsl::render_source().into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render water pipeline layout"),
            bind_group_layouts: &[
                Some(parts.frame_bgl),
                Some(parts.water_material_bgl),
                Some(parts.shadow_bgl),
                Some(&render_layout),
            ],
            immediate_size: 0,
        });
        let pipeline = |vs: &str, second_pass: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(vs),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &render_shader,
                    entry_point: Some(vs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: parts.buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &render_shader,
                    entry_point: Some("fs_water"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: parts.target_format,
                        blend: Some(crate::gpu::blend_state(crate::scene::Blend::Alpha)),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: parts.primitive,
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    // With the refraction the water is drawn whole and hides what lies under it.
                    // The lake's second pass draws the same surface again over its own depth, so
                    // it neither writes nor rejects an equal depth (RENDER-01-67).
                    depth_write_enabled: Some(parts.refraction && !second_pass),
                    depth_compare: Some(if second_pass {
                        wgpu::CompareFunction::LessEqual
                    } else {
                        wgpu::CompareFunction::Less
                    }),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: parts.multisample,
                multiview_mask: None,
                cache: None,
            })
        };
        let grid: SeaGrid = SEA_GRID;
        let (grid_vertices, grid_indices) = if present {
            grid.mesh()
        } else {
            (Vec::new(), Vec::new())
        };
        let sea_vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render sea grid vertices"),
            size: (grid_vertices.len().max(1) * crate::scene::VERTEX_BYTES) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&sea_vertices, 0, bytemuck::cast_slice(&grid_vertices));
        let sea_indices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render sea grid indices"),
            size: (grid_indices.len().max(1) * 4) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&sea_indices, 0, bytemuck::cast_slice(&grid_indices));

        FluidGpu {
            sea_pipeline: pipeline("vs_sea", false),
            lake_pipeline: pipeline("vs_lake", false),
            lake_second_pipeline: pipeline("vs_lake", true),
            sea_body_pipeline: pipeline("vs_sea_body", false),
            render_layout,
            render_group: Mutex::new(None),
            uniform,
            views: RenderViews {
                detail: [plain_view(&detail_a), plain_view(&detail_b)],
                wrap: repeat_sampler(device, "sf-render water sampler"),
                edge,
                field_a: field_a_view,
                field_b: field_b_view,
                ocean_a: ocean_a_view,
                ocean_b: ocean_b_view,
                surface: surface_view,
                patterns: patterns_view,
                blank: plain_view(&blank),
                blank_depth: plain_view(&blank_depth),
                lake_frames: plain_view(&lake_frames),
            },
            depth_resolve: DepthResolve {
                pipeline: depth_pipeline,
                layout: depth_layout,
                uniform: depth_uniform,
                single_pipeline,
                single_layout,
            },
            ocean_pipeline: compute("cs_ocean", &ocean_pipeline_layout),
            shift_pipeline: compute("cs_shift", &sim_pipeline_layout),
            step_pipeline: compute("cs_step", &sim_pipeline_layout),
            surface_pipeline: compute("cs_surface", &sim_pipeline_layout),
            patterns_pipeline: compute("cs_patterns", &ocean_pipeline_layout),
            ocean_group,
            compute_groups,
            pokes,
            sea_vertices,
            sea_indices,
            sea_index_count: grid_indices.len() as u32,
            field,
            refraction: parts.refraction,
            baked_wind: wind.direction,
            present,
            sea_look: SeaLook::default(),
            sea_flash: 0.0,
            mirror_plane: Mutex::new(None),
            state: Mutex::new(FluidState::default()),
            _textures: vec![
                field_a,
                field_b,
                ocean_a,
                ocean_b,
                states[0].clone(),
                states[1].clone(),
                surface,
                patterns,
                detail_a,
                detail_b,
                blank,
                blank_depth,
                lake_frames,
            ],
        }
    }

    /// Whether the scene has water.
    pub fn present(&self) -> bool {
        self.present
    }

    /// Whether the water refracts the opaque pass (it then needs the pass resolved apart).
    pub fn refracts(&self) -> bool {
        self.refraction && self.present
    }

    /// The plane a planar reflection mirrors (ours, RENDER-01-23): the water under the camera's
    /// focus, else the water nearest the focus. `None` without water.
    pub fn reflection_plane(&self, target: Vec3) -> Option<f32> {
        self.present.then(|| {
            self.field
                .as_ref()
                .map_or(super::sea_level(), |f| f.reflection_plane(target))
        })
    }

    /// Whether the reflection's handover still lets the mirror show (RENDER-01-33): the
    /// camera's view pitch inside the handover band. Past the band's end the mirror's weight
    /// is zero everywhere and the pass draws nothing.
    pub fn reflection_handover_open(&self, camera: &crate::camera::Camera) -> bool {
        let to_look = camera.target - camera.eye;
        let pitch = to_look
            .y
            .atan2((to_look.x * to_look.x + to_look.z * to_look.z).sqrt());
        pitch.abs() < super::REFLECTION_HANDOVER_END
    }

    /// The water's reach in boxes (x, y, z low then high), `None` without a water field
    /// (PERF-01-GPU-61).
    pub fn mirror_boxes(&self) -> Option<&[[f32; 6]]> {
        self.field.as_ref().map(WaterField::boxes)
    }

    /// Whether the terrain hides all of one of the water's boxes from ye.
    pub fn box_hidden_from(&self, eye: Vec3, b: &[f32; 6]) -> bool {
        self.field
            .as_ref()
            .is_some_and(|f| f.box_hidden_from(eye, b))
    }

    /// Whether the mirror pass draws this frame (ours, water2): with the camera far above the
    /// sea the near gate zeroes the mirror's weight anyway (the owner's "the ocean stays the
    /// distant version until way closer"), so the pass is skipped and the sea keeps the shipped
    /// distant look; a lake's plane keeps the pass at every distance.
    pub fn mirror_pass_wanted(&self, eye_y: f32, plane: Option<f32>) -> bool {
        let Some(h) = plane else {
            return false;
        };
        eye_y - h < NEAR_WATER_FAR + 2.0 || !self.field.as_ref().is_some_and(|f| f.is_sea_plane(h))
    }

    /// The plane to mirror this frame, by what the view sees, held stable from frame to frame
    /// (ours, RENDER-01-26): [`plane_with_hysteresis`](super::plane_with_hysteresis) keeps the
    /// previous plane while it is still plausible, so the mirror choice does not flap between
    /// candidate bodies as the camera moves. `None` without water.
    #[allow(clippy::too_many_arguments)]
    pub fn reflection_plane_in_view(
        &self,
        eye: Vec3,
        target: Vec3,
        forward: Vec3,
        right: Vec3,
        up: Vec3,
        tan_half_h: f32,
        tan_half_v: f32,
    ) -> Option<f32> {
        if !self.present {
            return None;
        }
        let Some(field) = self.field.as_ref() else {
            return Some(super::sea_level());
        };
        let hits = field.reflection_plane_hits(eye, forward, right, up, tan_half_h, tan_half_v);
        let mut held = self
            .mirror_plane
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let picked = super::plane_with_hysteresis(&hits, *held)
            .unwrap_or_else(|| field.reflection_plane(target));
        *held = Some(picked);
        Some(picked)
    }

    /// The sea's look (ours, RENDER-01-26: the wild-sea study; `flash` is the lightning's
    /// strength 0..1, ignored by the calm water).
    pub fn set_sea_look(&mut self, look: SeaLook, flash: f32) {
        self.sea_look = look;
        self.sea_flash = if look.is_wild() {
            flash.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    /// The water field's texture, per texel `(drawn ground, level, void, 0)` in world units,
    /// for the weather pass's splashes (RENDER-03, ours: the pass asks where a drop's fall
    /// ends). A 1x1 texel of very deep sea when the scene has no water.
    pub fn ground_field(&self) -> &wgpu::TextureView {
        &self.views.field_a
    }

    /// The sea's look this frame.
    pub fn sea_look(&self) -> SeaLook {
        self.sea_look
    }

    /// Resolve the opaque depth to linear eye distances (`R32Float`), for the water's soft
    /// shoreline (ours, RENDER-01-23) and the clouds' march (lane clouds-r46).
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_depth(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        output: &wgpu::TextureView,
        near: f32,
        far: f32,
    ) {
        self.resolve_depth_samples(device, queue, encoder, depth, output, near, far, true);
    }

    /// The single-sample frame's resolve (lane clouds-r46: its depth is a plain texture).
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_depth_single(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        output: &wgpu::TextureView,
        near: f32,
        far: f32,
    ) {
        self.resolve_depth_samples(device, queue, encoder, depth, output, near, far, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_depth_samples(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        output: &wgpu::TextureView,
        near: f32,
        far: f32,
        multisampled: bool,
    ) {
        queue.write_buffer(
            &self.depth_resolve.uniform,
            0,
            bytemuck::cast_slice(&[near, far, 0.0, 0.0]),
        );
        let (layout, pipeline) = if multisampled {
            (&self.depth_resolve.layout, &self.depth_resolve.pipeline)
        } else {
            (
                &self.depth_resolve.single_layout,
                &self.depth_resolve.single_pipeline,
            )
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render water depth"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.depth_resolve.uniform.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sf-render water depth resolve"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Queue a splash at `at` (renderer space) of `strength` (1: a spell's impact) at the
    /// water clock's `time`.
    pub fn splash(&self, at: Vec3, strength: f32, time: f32) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.interaction.splash(Splash {
            at: [at.x, at.z],
            strength: strength.max(0.0),
            time,
        });
    }

    /// Write the frame's uniform and disturbances and plan its passes.
    pub fn prepare(&self, queue: &wgpu::Queue, view: &FluidView<'_>) {
        if !self.present {
            return;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let t = view.seconds;
        let dt = state.last_time.map_or(0.0, |l| t - l);
        state.last_time = Some(t);
        let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        state.pending += dt;
        let steps = ((state.pending / SIM_STEP).floor() as u32).min(SIM_MAX_STEPS);
        state.pending -= steps as f32 * SIM_STEP;
        if state.pending > SIM_STEP {
            // A long frame: its remaining time is dropped.
            state.pending = 0.0;
        }
        let window = SimWindow::around([view.target.x, view.target.z]);
        let shift = state.window.map(|w| {
            [
                window.origin[0] - w.origin[0],
                window.origin[1] - w.origin[1],
            ]
        });
        state.window = Some(window);
        let disturbances =
            state
                .interaction
                .disturbances(view.figures, self.field.as_ref(), window, t, steps);
        let mut pokes: Vec<[f32; 4]> = Vec::with_capacity(disturbances.len() * 2);
        for d in &disturbances {
            pokes.push([d.at[0], d.at[1], d.radius, d.force]);
            pokes.push([d.foam, 0.0, 0.0, 0.0]);
        }
        if !pokes.is_empty() {
            queue.write_buffer(&self.pokes, 0, bytemuck::cast_slice(&pokes));
        }
        state.plan = Plan {
            shift: shift.filter(|s| *s != [0, 0]),
            steps,
        };
        let uniform = self.uniform_for(view, window, shift.unwrap_or([0, 0]), disturbances.len());
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
    }

    fn uniform_for(
        &self,
        view: &FluidView<'_>,
        window: SimWindow,
        shift: [i32; 2],
        disturbances: usize,
    ) -> FluidUniform {
        let t = view.seconds;
        let grid = SEA_GRID;
        // The grid's centre: ahead of the eye towards what it looks at, snapped to its spacing.
        let ahead = [view.target.x - view.eye.x, view.target.z - view.eye.z];
        let reach = ahead[0].hypot(ahead[1]);
        let lead = (reach * GRID_LEAD.0).min(GRID_LEAD.1) / reach.max(1e-3);
        let centre = [
            ((view.eye.x + ahead[0] * lead) / grid.spacing).round() * grid.spacing,
            ((view.eye.z + ahead[1] * lead) / grid.spacing).round() * grid.spacing,
        ];
        let pair = |layers: [WaterLayer; 2]| {
            let [a, b] = layers.map(|l| l.offset(t));
            [a[0], a[1], b[0], b[1]]
        };
        let [density, amplitude, _speed] = LAKE_WAVES;
        // The camera's view pitch (the depression of the eye-to-look ray, radians, positive
        // down): the reflection's handover term reads it (RENDER-01-33). A low RPG camera
        // keeps the planar mirror; tilting toward top-down hands the reflection to the sky
        // cube before the mirror's steep view would read stretched.
        let to_look = view.target - view.eye;
        let view_pitch = to_look
            .y
            .atan2((to_look.x * to_look.x + to_look.z * to_look.z).sqrt());
        // The two travelling phases of the wind's ripple train, each wrapped at its own full
        // turn ([`super::swell_phases`], the owner's round-33 clock finding).
        let [phase, phase2] = super::swell_phases(t);
        // The water's body keeps only this share of its chroma at night (ours; the light's own
        // night rule is `lighting::night_gain`, RENDER-01-05, and no longer a chroma keep).
        let keep = if view.light.night {
            WATER_NIGHT_CHROMA
        } else {
            1.0
        };

        let drive = view.drive;
        let wind = drive.wind;
        let corner = window.corner();
        let side = self.field.as_ref().map_or(1, |f| f.side) as f32;
        let f0 = if self.refraction { FLUID_F0 } else { WATER_F0 };
        // The sea fogs at the weather's own `oceanfog` reach (RENDER-03-14, the shipped
        // WeatherN row): the water evaluates the land's curve at the distance scaled by the
        // two ends' ratio — the clear 3000 keeps the land's own scale, the cloudy 600 and the
        // storm's 300 close the sea in sooner.
        let ocean_scale = view.light.fog_curve.map_or(1.0, |curve| {
            let land = crate::lighting::fog_end(curve, 0.0).max(1.0);
            land / view.light.oceanfog.max(1.0)
        });
        FluidUniform {
            window: [corner[0], corner[1], SIM_TEXEL, SIM_TEXELS as f32],
            step: [shift[0] as f32, shift[1] as f32, SIM_STEP, t],
            cascade: [
                CASCADE_TILES[0],
                CASCADE_TILES[1],
                LAKE_CHOP * drive.lake_chop.max(0.0),
                CHOPPINESS,
            ],
            grid: [centre[0], centre[1], grid.spacing, grid.core as f32],
            grid2: [
                grid.tau(),
                super::sea_level(),
                RIPPLE_SPEED,
                disturbances as f32,
            ],
            shore: [
                SHORE_WAVE[0],
                SHORE_WAVE[1],
                SHORE_WAVE[2],
                LAKE_SHORE_SHARE,
            ],
            look: [
                f32::from(u8::from(self.refraction)),
                view.width.max(1) as f32,
                view.height.max(1) as f32,
                f0,
            ],
            sea_absorb: [SEA_ABSORB[0], SEA_ABSORB[1], SEA_ABSORB[2], WATER_HAZE],
            lake_absorb: [LAKE_ABSORB[0], LAKE_ABSORB[1], LAKE_ABSORB[2], WATER_HAZE],
            tone: [keep, DETAIL_STRENGTH * RIPPLE_STRENGTH, CAUSTICS, FOAM],
            layers_sea: pair(OCEAN_LAYERS),
            layers_lake: pair(LAKE_LAYERS),
            sizes: [
                LAYER_TILE * OCEAN_LAYERS[0].scale,
                LAYER_TILE * OCEAN_LAYERS[1].scale,
                LAYER_TILE * LAKE_LAYERS[0].scale,
                LAYER_TILE * LAKE_LAYERS[1].scale,
            ],
            map: [
                crate::std_camera::CELL_SIZE,
                side,
                f32::from(u8::from(self.field.is_some())),
                debug_view(),
            ],
            lake_waves: [
                density * WIND_RIPPLE_FREQUENCY,
                amplitude * drive.train.max(0.0),
                phase,
                phase2,
            ],
            wind: [wind.direction[0], wind.direction[1], wind.speed, 0.0],
            reflection: [
                view.reflection_level.unwrap_or(0.0),
                f32::from(u8::from(view.reflection_level.is_some())),
                REFLECTION_DISTORTION * drive.mirror.max(0.0),
                f32::from(u8::from(self.refraction)),
            ],
            sea: [
                self.sea_look.code(),
                self.sea_flash,
                ocean_scale,
                drive.sea_state.max(0.0),
            ],
            depth_range: [view.near, view.far, view_pitch, 0.0],
            align: {
                // The rotation that takes the baked wind's direction onto the resolved one.
                let [c, s] = if drive.aligned {
                    super::spectrum_turn(self.baked_wind, wind.direction)
                } else {
                    [1.0, 0.0]
                };
                let pivot = side * crate::std_camera::CELL_SIZE * 0.5;
                [c, s, pivot, pivot]
            },
            calm: [
                drive.detail.max(0.0),
                drive.mini.max(0.0),
                f32::from(u8::from(drive.aligned)),
                // The mirror lookup's greatest carry over the reach (PERF-01-WATER-16): the
                // shader clamps itself here and the scissor's rectangle is grown by it.
                mirror_displacement_bound(&drive),
            ],
        }
    }

    /// Encode the frame's compute passes: the ocean's tiles, the window's shift, the planned
    /// simulation steps and the surface the water is drawn from.
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        if !self.present {
            return;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let plan = std::mem::take(&mut state.plan);
        let mut current = state.current;
        let ocean_groups = OCEAN_TEXELS.div_ceil(8);
        let sim_groups = SIM_TEXELS.div_ceil(8);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("sf-render fluid"),
            timestamp_writes: None,
        });
        pass.set_bind_group(0, &self.ocean_group, &[]);
        pass.set_pipeline(&self.ocean_pipeline);
        pass.dispatch_workgroups(ocean_groups, ocean_groups, 2);
        pass.set_pipeline(&self.patterns_pipeline);
        let pattern_groups = PATTERN_TEXELS.div_ceil(8);
        pass.dispatch_workgroups(pattern_groups, pattern_groups, 1);
        let run = |pass: &mut wgpu::ComputePass<'_>,
                   pipeline: &wgpu::ComputePipeline,
                   current: &mut usize| {
            if let Some(group) = self.compute_groups.get(*current) {
                pass.set_bind_group(0, group, &[]);
                pass.set_pipeline(pipeline);
                pass.dispatch_workgroups(sim_groups, sim_groups, 1);
                *current = 1 - *current;
            }
        };
        if plan.shift.is_some() {
            run(&mut pass, &self.shift_pipeline, &mut current);
        }
        for _ in 0..plan.steps {
            run(&mut pass, &self.step_pipeline, &mut current);
        }
        // The surface reads the present state (and writes no state).
        let mut surface_current = current;
        run(&mut pass, &self.surface_pipeline, &mut surface_current);
        state.current = current;
    }

    /// The render group (group 3), sampling `scene_colour` (the opaque pass resolved, of
    /// `size`) for the refraction, `reflection` (the planar reflection, RENDER-01-23) and
    /// `scene_depth` (the resolved opaque depth, of `size`) for the soft shoreline; a blank texel
    /// stands in where one is absent.
    pub fn render_group(
        &self,
        device: &wgpu::Device,
        scene_colour: Option<(&wgpu::TextureView, (u32, u32))>,
        reflection: Option<&wgpu::TextureView>,
        reflection_size: Option<(u32, u32)>,
        reflection_id: u64,
        scene_depth: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        let key = render_group_key(
            scene_colour.map(|s| s.1),
            reflection.and(reflection_size),
            reflection_id,
        );
        let mut cached = self
            .render_group
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((k, group)) = cached.as_ref() {
            if *k == key {
                return group.clone();
            }
        }
        let v = &self.views;
        let colour = scene_colour.map_or(&v.blank, |s| s.0);
        let reflection = reflection.unwrap_or(&v.blank);
        let depth = scene_depth.unwrap_or(&v.blank_depth);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render fluid render"),
            layout: &self.render_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&v.detail[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&v.detail[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&v.wrap),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&v.field_a),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&v.field_b),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&v.edge),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&v.ocean_a),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&v.ocean_b),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&v.surface),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(colour),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: wgpu::BindingResource::TextureView(&v.patterns),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: wgpu::BindingResource::TextureView(reflection),
                },
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 14,
                    resource: wgpu::BindingResource::TextureView(&v.lake_frames),
                },
            ],
        });
        *cached = Some((key, group.clone()));
        group
    }

    /// The lakes' pipeline (their cells come from the scene's water mesh).
    pub fn lake_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.lake_pipeline
    }

    /// The lakes' second draw pass (RENDER-01-67): over the first pass's own depth.
    pub fn lake_second_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.lake_second_pipeline
    }

    /// A sea body drawn at its own surface (`Material::water_level`, SF2-RENDER-WATER): the
    /// submesh's own vertices at their height, shaded with the sea's colour and look.
    pub fn sea_body_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.sea_body_pipeline
    }

    /// Draw the sea's grid with instance `instance` (the water node's slot; its material group
    /// must be bound).
    pub fn draw_sea(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        group: &wgpu::BindGroup,
        instance: u32,
    ) -> u64 {
        if self.sea_index_count == 0 {
            return 0;
        }
        pass.set_pipeline(&self.sea_pipeline);
        pass.set_bind_group(3, group, &[]);
        pass.set_vertex_buffer(0, self.sea_vertices.slice(..));
        pass.set_index_buffer(self.sea_indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.sea_index_count, 0, instance..instance + 1);
        u64::from(self.sea_index_count / 3)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// The mirror lookup's carry for a surface slope `s` and a unit eye ray `v`, exactly as
    /// `mirror_point` computes it (`reflect(-v, normalize(s, 1)) - reflect(-v, up)`), before the
    /// reach multiplies it. `up` is +y and `s` is the horizontal slope in x and z.
    fn carry(s: [f32; 2], v: [f32; 3]) -> f32 {
        let inv = 1.0 / (1.0 + s[0] * s[0] + s[1] * s[1]).sqrt();
        let n = [s[0] * inv, inv, s[1] * inv];
        let d = v[0] * n[0] + v[1] * n[1] + v[2] * n[2];
        let r = [
            -v[0] + 2.0 * d * n[0],
            -v[1] + 2.0 * d * n[1],
            -v[2] + 2.0 * d * n[2],
        ];
        // The flat ray: reflect(-v, up) = (-v.x, v.y, -v.z).
        let f = [-v[0], v[1], -v[2]];
        ((r[0] - f[0]).powi(2) + (r[1] - f[1]).powi(2) + (r[2] - f[2]).powi(2)).sqrt()
    }

    /// The mirror target can change size at an unchanged frame size (the options' reflection
    /// level), and the water's bind group must then be rebuilt, or it samples the old picture.
    #[test]
    fn the_water_rebinds_when_the_mirror_target_changes() {
        let frame = Some((3840, 2160));
        let full = render_group_key(frame, Some((4416, 2484)), 1);
        assert_ne!(full, render_group_key(frame, Some((2208, 1242)), 1));
        assert_ne!(full, render_group_key(frame, None, 1));
        assert_eq!(full, render_group_key(frame, Some((4416, 2484)), 1));
        // The same size, another texture: a rebuilt target, or the veiled copy of the sea's.
        assert_ne!(full, render_group_key(frame, Some((4416, 2484)), 2));
    }

    /// PERF-01-WATER-16: the lookup's carry is at most `2 sin(atan(|s|))` for every eye direction
    /// and every slope - the number the scissor and the shader's own clamp use.
    #[test]
    fn the_mirrors_carry_is_bounded_by_the_surfaces_slope() {
        let bound = |s: f32| 2.0 * s / (1.0 + s * s).sqrt();
        let mut worst = 0.0_f32;
        for i in 0..=30 {
            let s = i as f32 * 0.1;
            for j in 0..12 {
                let phi = j as f32 * std::f32::consts::TAU / 12.0;
                let slope = [s * phi.cos(), s * phi.sin()];
                for k in 0..=40 {
                    // The eye ray's pitch over the water, at two azimuths: along the slope and
                    // across it (the carry's extremes both lie on the along-slope meridian).
                    let pitch = -1.5 + k as f32 * 0.075;
                    for az in [0.0_f32, std::f32::consts::FRAC_PI_2] {
                        let v = [pitch.cos() * az.cos(), pitch.sin(), pitch.cos() * az.sin()];
                        let c = carry(slope, v);
                        assert!(
                            c <= bound(s) + 1e-5,
                            "s {s} v {v:?}: carry {c} > {}",
                            bound(s)
                        );
                        worst = worst.max(c);
                    }
                }
            }
        }
        // The bound is attained, not a loose corner: a horizontal eye ray along the slope.
        for s in [0.2_f32, 0.5, 1.0, 2.0] {
            let c = carry([s, 0.0], [-1.0, 0.0, 0.0]);
            assert!((c - bound(s)).abs() < 1e-5, "s {s}: {c} vs {}", bound(s));
        }
        assert!(worst >= bound(3.0) - 1e-5);
    }

    /// PERF-01-WATER-16: the frame's bound comes from the shader's own slope terms and is a
    /// quarter of the old `2` on the shipped water; a calm surface's is zero.
    #[test]
    fn the_frames_slope_terms_bound_the_mirrors_carry() {
        let shipped = WaterDrive::shipped();
        let bound = mirror_displacement_bound(&shipped);
        assert!((bound - 0.49).abs() < 0.01, "shipped bound {bound}");
        // The biggest drive the weather director hands the water (orchestra's clamps): chop
        // 2.4, so train 2.4, detail 1.5, mini 1.6, mirror 1.8.
        let storm = WaterDrive {
            train: 2.4,
            mirror: 1.8,
            detail: 1.5,
            mini: 1.6,
            ..shipped
        };
        assert!(mirror_displacement_bound(&storm) <= 1.0, "storm");
        // No slope terms at all (dead air: every factor 0): a flat mirror.
        let still = WaterDrive {
            train: 0.0,
            detail: 0.0,
            mini: 0.0,
            ..shipped
        };
        assert_eq!(mirror_slope_bound(&still), 0.0);
        assert_eq!(mirror_displacement_bound(&still), 0.0);
    }
}
