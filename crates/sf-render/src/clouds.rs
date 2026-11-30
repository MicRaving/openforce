// SPDX-License-Identifier: GPL-3.0-or-later
//! The volumetric clouds (lane clouds-r46; RENDER-01-16, RENDER-11-CLOUDS).
//!
//! The owner's round-46 finding: "the current clouds look more like stains". The deck used to be
//! marched inside the sky shader itself - five samples along the view at full resolution, per
//! pixel, with a three-octave value noise - and shaded with one flat colour scaled by a single
//! shade read. A five-sample march of a slab is a smear, and a smear is a stain.
//!
//! This module draws the deck the way a ray-marched volume is drawn:
//! 1. **The march** (`fs_clouds`) runs at [`CloudQuality::divisor`] of the window's resolution.
//!    Each pixel is a ray from the eye; the ray enters the slab at the deck's base
//!    ([`CLOUD_ALTITUDE`]) and leaves it at the top ([`CLOUD_THICKNESS`]), and the steps along
//!    that stretch accumulate transmittance and in-scattered light: the sun's own short march
//!    through the density gives a lit crown and a shaded base, and a two-lobe phase function
//!    (forward scattering towards the sun, a soft back lobe) gives the silver lining. The march
//!    runs before the main pass, from the frame's own camera, and reads no scene depth
//!    (CLOUD-1): the deck never draws over a tree or a figure because they draw after it.
//! 2. **The upsample** (`fs_clouds_upsample`) reads the march at full resolution (bilinear).
//! 3. **The composite** (`fs_clouds_composite`) blends the deck over the sky in the main pass,
//!    under the sun and the moon; the fog of war's veil (when it draws) blends over that.
//!
//! The density is the same function the world's light reads for the cloud shadow
//! (`shaders::COMMON_WGSL`'s `cloud_density`), so a shadow on the ground belongs to a cloud the
//! player can see. The deck's coverage follows the weather kind and its drift the director's
//! accumulated wind phase (`frame.drift`, RENDER-03-15/18).
//!
//! The frame's rows are positional (RENDER-01-17), so the shader's `Frame` mirrors the main one
//! exactly up to the rows it reads; `shafts::tests::frame_rows` pins it.

/// The march's resolution divisor of the window at the default quality (ours: half; the
/// upsample filters it bilinearly, so half still reads as a cloud).
pub const CLOUD_DIVISOR: u32 = 2;
/// The low setting's divisor.
pub const CLOUD_DIVISOR_LOW: u32 = 4;
/// How many samples the view's march takes through the slab at the default quality.
pub const CLOUD_STEPS: u32 = 24;
/// How many samples the low setting's march takes.
pub const CLOUD_STEPS_LOW: u32 = 16;
/// How many taps the sun's march takes at each sample (ours: a lit crown, a shaded base).
pub const CLOUD_SUN_STEPS: u32 = 3;
/// The slab's base above the map, world units (ours, vis-l7; the shader's `CLOUD_ALTITUDE`).
pub const CLOUD_ALTITUDE: f32 = 140.0;
/// The slab's depth, world units (RENDER-02-10: 90, so a cloud is as tall as it is broad).
pub const CLOUD_THICKNESS: f32 = 90.0;
/// The extinction per unit of density and world unit: how quickly a dense cloud hides the sky.
pub const CLOUD_EXTINCTION: f32 = 0.09;

/// The cloud quality setting (the video options' "clouds" row; the default is
/// [`CloudQuality::High`], which meets the owner's 0.5 ms budget at 1440p).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CloudQuality {
    /// No clouds: the sky shows the dome, the stars and the sun alone, and the deck casts no
    /// shadow.
    Off,
    /// The march at a quarter of the window, 16 steps.
    Low,
    /// The march at half of the window, 24 steps (the default).
    #[default]
    High,
}

impl CloudQuality {
    /// The setting's name in the config and the video options.
    pub fn name(self) -> &'static str {
        match self {
            CloudQuality::Off => "off",
            CloudQuality::Low => "low",
            CloudQuality::High => "high",
        }
    }

    /// The setting of a name (unknown names take the default).
    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "off" | "0" => CloudQuality::Off,
            "low" | "1" => CloudQuality::Low,
            _ => CloudQuality::High,
        }
    }

    /// The march's divisor of the window.
    pub fn divisor(self) -> u32 {
        match self {
            CloudQuality::Off => 1,
            CloudQuality::Low => CLOUD_DIVISOR_LOW,
            CloudQuality::High => CLOUD_DIVISOR,
        }
    }

    /// The march's step count.
    pub fn steps(self) -> u32 {
        match self {
            CloudQuality::Off => 0,
            CloudQuality::Low => CLOUD_STEPS_LOW,
            CloudQuality::High => CLOUD_STEPS,
        }
    }

    /// Whether the deck draws at all.
    pub fn draws(self) -> bool {
        self != CloudQuality::Off
    }

    /// The setting `OPENFORCE_CLOUDS` asks for (`off`/`low`/`high`), else the default. A
    /// measuring aid like `OPENFORCE_GODRAYS`, and the A/B of the budget.
    pub fn from_env() -> Self {
        match std::env::var("OPENFORCE_CLOUDS") {
            Ok(v) => Self::from_name(&v),
            Err(_) => Self::default(),
        }
    }
}

/// The march target's size for a window (never empty).
pub fn target_size(width: u32, height: u32, divisor: u32) -> (u32, u32) {
    let d = divisor.max(1);
    ((width / d).max(16), (height / d).max(16))
}

/// The march's own uniform: the march's size, the step count and whether the deck draws.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct MarchUniform {
    /// (width, height, the step count, whether the deck draws).
    size: [f32; 4],
    /// (the camera's far distance, -, -, -): a scene depth at the far plane is sky.
    far: [f32; 4],
}

/// The cloud pass: the march's target and pipeline, the upsample and the composite.
pub struct CloudGpu {
    /// The quality setting (`0` off, `1` low, `2` high): an atomic, so a frame's `&self` can
    /// follow a resized window or a changed setting.
    quality: std::sync::atomic::AtomicU8,
    /// The march's target (rgb the in-scattered light, a the transmittance) and its view.
    march_view: wgpu::TextureView,
    /// A 1x1 `Rgba16Float` view for the colour slot a pass does not sample.
    placeholder_view: wgpu::TextureView,
    march_pipeline: wgpu::RenderPipeline,
    /// The upsample's full-resolution target and its pipeline.
    full_view: wgpu::TextureView,
    upsample: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    /// The layouts the per-frame bind groups are built from.
    march_bgl: wgpu::BindGroupLayout,
    plain_bgl: wgpu::BindGroupLayout,
    /// The march's own uniform (width, height, steps, draw): bound at the frame group's
    /// binding 1, so the frame group is the only one with a uniform.
    march_uniform: wgpu::Buffer,
    depth_sampler: wgpu::Sampler,
    sampler: wgpu::Sampler,
    /// The march's size (`w << 16 | h`): an atomic, like the quality.
    size: std::sync::atomic::AtomicU32,
    target_format: wgpu::TextureFormat,
    samples: u32,
    /// The device's limit on a texture's side (the window's size is clamped to it).
    max_side: u32,
    _textures: Vec<wgpu::Texture>,
}

const CLOUD_WGSL: &str = r#"


struct March {
    // (the march's width, its height, the step count, whether the deck draws).
    size: vec4<f32>,
    far: vec4<f32>,
};
@group(1) @binding(0) var<uniform> march: March;
// The scene's depth as the water's own resolve writes it: a linear eye distance in world units
// (R32Float), 0 where nothing was drawn. Read as a plain float texture.
@group(1) @binding(1) var scene_depth: texture_2d<f32>;
@group(1) @binding(2) var depth_sampler: sampler;
@group(1) @binding(3) var march_tex: texture_2d<f32>;
@group(1) @binding(4) var march_sampler: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_full(@builtin(vertex_index) index: u32) -> VsOut {
    let x = f32((index << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(index & 2u) * 2.0 - 1.0;
    var out: VsOut;
    out.clip = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>(x * 0.5 + 0.5, 0.5 - y * 0.5);
    return out;
}

// The deck's own constants (the density's altitude, thickness and octaves come from the common
// module, shared with the world's cloud shadow).
const CLOUD_EXTINCTION: f32 = 0.09;
const CLOUD_SUN_STEPS: i32 = 3;

// How much of the sun reaches a point inside the deck: the sun's own short march through the
// density, so a dense crown shadows the body under it and a low sun rakes the layer.
fn deck_sun_light(p: vec3<f32>, sun: vec3<f32>) -> f32 {
    var depth = 0.0;
    let reach = CLOUD_THICKNESS * 0.9 / max(sun.y, 0.25);
    let step = reach / f32(CLOUD_SUN_STEPS);
    for (var i = 0; i < CLOUD_SUN_STEPS; i = i + 1) {
        let q = p + sun * ((f32(i) + 0.5) * step);
        depth = depth + cloud_density(q) * step;
    }
    return exp(-depth * CLOUD_EXTINCTION * 1.6);
}

// The two-lobe phase: a forward lobe towards the sun (the silver lining) and a soft back lobe.
fn cloud_phase(cos_theta: f32) -> f32 {
    let forward = 0.62 * pow(max(cos_theta, 0.0), 8.0);
    let back = 0.30 * (0.5 - 0.5 * cos_theta);
    return 0.16 + forward + back;
}

// The ray's stretch inside the slab: `t0` where it enters, `t1` where it leaves (or the eye's
// distance to the scene, whichever comes first; y <= x means the ray misses the slab).
fn slab_range(eye: vec3<f32>, dir: vec3<f32>, scene_t: f32) -> vec2<f32> {
    let top = CLOUD_ALTITUDE + CLOUD_THICKNESS;
    if (abs(dir.y) < 1e-4) {
        if (eye.y < CLOUD_ALTITUDE || eye.y > top) {
            return vec2<f32>(0.0, -1.0);
        }
        return vec2<f32>(0.0, scene_t);
    }
    // The two slab planes' crossings, sorted (a camera below the slab looking up meets the base
    // first; one above looking down meets the top first). A slab behind the eye is no slab.
    let ta = (CLOUD_ALTITUDE - eye.y) / dir.y;
    let tb = (top - eye.y) / dir.y;
    let enter = min(ta, tb);
    let leave = max(ta, tb);
    if (leave <= 0.0) {
        return vec2<f32>(0.0, -1.0);
    }
    return vec2<f32>(max(enter, 0.0), min(leave, scene_t));
}

// The scene's distance along the ray at a uv. The depth target is the water's own resolve: a
// linear eye distance in world units, 0 where nothing was drawn (the sky).
fn scene_distance(uv: vec2<f32>) -> f32 {
    let d = textureSampleLevel(scene_depth, depth_sampler, uv, 0.0).r;
    // 0 where nothing was drawn, the camera's far distance where the depth is cleared: both sky.
    if (d <= 0.0 || d >= march.far.x * 0.999) {
        return 1e9;
    }
    return d;
}

@fragment
fn fs_clouds(in: VsOut) -> @location(0) vec4<f32> {
    if (march.size.w < 0.5 || frame.cloud_moon.w < 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let dir = normalize(frame.cam_forward.xyz
        + frame.cam_right.xyz * ((in.uv.x * 2.0 - 1.0) * frame.sky_misc.z)
        + frame.cam_up.xyz * ((1.0 - in.uv.y * 2.0) * frame.sky_misc.w));
    let eye = frame.eye.xyz;
    let sun = normalize(frame.sun_dir.xyz);
    // No scene depth (CLOUD-1, RENDER-11-01): the march runs before the main pass, so the only
    // depth it could read is the previous frame's, whose silhouettes trail the camera's turn.
    // The draw order hides the deck behind everything the frame draws (sky, deck, then the
    // rest), so the ray only ends where it leaves the slab.
    let slab = slab_range(eye, dir, 1e9);
    // The deck fades into the horizon haze with distance (900 to 2600 units): a far
    // sheet is a few pixels thick and the march cannot resolve it.
    let fade = 1.0 - smoothstep(900.0, 2600.0, slab.x);
    let range = vec2<f32>(slab.x, min(slab.y, slab.x + 120.0));
    if (range.y <= range.x || fade <= 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    // At least one step: a step count of 0 (a march the renderer did not fill) would divide by
    // zero, and the whole deck would read as transparent.
    let steps = max(i32(march.size.z), 1);
    let dt = (range.y - range.x) / f32(steps);
    let cos_theta = dot(dir, sun);
    let phase = cloud_phase(cos_theta);
    // The deck's colours are the sky's own (RENDER-01-11: `layersun` towards the sun and
    // `layermoon` away from it, the weather's cloud keys), decoded from the encoded light
    // factors this renderer keeps. The sun's own disc colour is far dimmer than the sky's
    // light - a deck shaded with it is a dark smear - so it only tints the forward lobe.
    let toward = clamp(cos_theta * 0.5 + 0.5, 0.0, 1.0);
    let cloud_base = mix(frame.cloud_moon.rgb, frame.cloud_sun.rgb, toward);
    let sun_up = smoothstep(-0.05, 0.25, sun.y);
    var trans = 1.0;
    var light = vec3<f32>(0.0);
    // A stable per-pixel offset (a Bayer-like interleave: no noise, and the upsample softens it).
    let px = floor(in.uv * march.size.xy);
    let jitter = fract(sin(dot(px, vec2<f32>(12.9898, 78.233))) * 43758.5453);
    for (var i = 0; i < steps; i = i + 1) {
        if (trans < 0.02) {
            break;
        }
        let t = range.x + (f32(i) + jitter) * dt;
        let p = eye + dir * t;
        let d = cloud_density(p);
        if (d <= 0.001) {
            continue;
        }
        let lit = deck_sun_light(p, sun);
        // The sky's own cloud shading (display space, as the old in-shader deck): a shaded base up to a
        // sunlit top, and the silver lining where the sun sits behind a thin edge.
        let shade = cloud_base * (0.28 + 0.90 * lit) + cloud_base * (phase - 0.16) * lit * 0.5 * sun_up;
        let sigma = d * CLOUD_EXTINCTION;
        let a = 1.0 - exp(-sigma * dt);
        light = light + trans * a * shade;
        trans = trans * (1.0 - a);
    }
    return vec4<f32>(light * fade, 1.0 - (1.0 - trans) * fade);
}

// The upsample: the march's bilinear tap at full resolution. It reads no scene depth (CLOUD-1):
// the march covers every pixel as open sky, so no tap belongs to another surface, and the
// depth a pass before the main pass could read is the previous frame's.
@fragment
fn fs_clouds_upsample(in: VsOut) -> @location(0) vec4<f32> {
    if (march.size.w < 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    return textureSampleLevel(march_tex, march_sampler, in.uv, 0.0);
}

// The composite: the deck over the sky, under the sun and the moon. The sky already carries the
// dome, the stars and the horizon haze; the deck's in-scattered light is added where it is thin
// and its own cloud colour shows through where it is dense. The output is the deck's
// premultiplied colour and its opacity, which the pass blends over the sky (`one`,
// `one - src alpha`): `light + cloud x (1 - transmittance)`.
@fragment
fn fs_clouds_composite(in: VsOut) -> @location(0) vec4<f32> {
    if (march.size.w < 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let deck = textureSampleLevel(march_tex, march_sampler, in.uv, 0.0);
    let opacity = 1.0 - deck.a;
    let dir = normalize(frame.cam_forward.xyz
        + frame.cam_right.xyz * ((in.uv.x * 2.0 - 1.0) * frame.sky_misc.z)
        + frame.cam_up.xyz * ((1.0 - in.uv.y * 2.0) * frame.sky_misc.w));
    let sun = normalize(frame.sun_dir.xyz);
    if (march.far.y > 0.5) {
        // OPENFORCE_CLOUDS_DEBUG=1: r the deck's opacity, g the scene distance / 3000, b the
        // slab's entry / 3000.
        let here = scene_distance(in.uv);
        let r = slab_range(frame.eye.xyz, dir, max(here, CLOUD_ALTITUDE + CLOUD_THICKNESS + 1.0));
        return vec4<f32>(opacity, clamp(here / 3000.0, 0.0, 1.0), clamp(r.x / 3000.0, 0.0, 1.0), 1.0);
    }
    // No depth mask here (O5-37, RENDER-11-CLOUDS): the composite draws right after the sky and
    // before the terrain, the objects and the translucent pass, so everything the frame draws
    // lies over the deck by order alone. The depth this pass can read is the previous frame's
    // resolve (the march runs after the main pass): masking with it cut each moving object's
    // and each swaying tree's last-frame silhouette out of the deck, which flickered and
    // smeared round them against the clouds.
    return vec4<f32>(deck.rgb, opacity);
}
"#;

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<MarchUniform>() as u64),
        },
        count: None,
    }
}

/// The scene's depth: the water's resolve writes a linear distance into an `R32Float` target,
/// which a shader reads as an unfilterable float texture.
fn depth_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn color_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

/// A sampler of the kind its texture needs: the march's and the upsample's targets are
/// `Rgba16Float` (filtering), the scene's depth is an unfilterable `R32Float` (non-filtering).
fn sampler_entry(binding: u32, filtering: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(if filtering {
            wgpu::SamplerBindingType::Filtering
        } else {
            wgpu::SamplerBindingType::NonFiltering
        }),
        count: None,
    }
}

fn plain_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("sf-render clouds layout"),
        entries: &[
            uniform_entry(0),
            depth_entry(1),
            sampler_entry(2, false),
            color_entry(3),
            sampler_entry(4, true),
        ],
    })
}

impl CloudGpu {
    /// Build the pass for a `width` x `height` window.
    pub fn new(
        device: &wgpu::Device,
        frame_bgl: &wgpu::BindGroupLayout,
        target_format: wgpu::TextureFormat,
        samples: u32,
        width: u32,
        height: u32,
        quality: CloudQuality,
    ) -> crate::error::R<CloudGpu> {
        let max_side = device.limits().max_texture_dimension_2d.max(1);
        // The full-resolution target (the upsample's) is the window's own size; the march's
        // target is its divisor's share.
        let (width, height) = (width.min(max_side).max(16), height.min(max_side).max(16));
        let size = target_size(width, height, quality.divisor());
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render clouds shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let plain_bgl = plain_layout(device);
        let march_bgl = plain_layout(device);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render clouds sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let depth_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render clouds depth sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let make = |label: &str, size: (u32, u32)| {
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
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let march_target = make("sf-render clouds march", size);
        let full_target = make("sf-render clouds", (width, height));
        let placeholder = make("sf-render clouds placeholder", (1, 1));
        let march_view = march_target.create_view(&wgpu::TextureViewDescriptor::default());
        let placeholder_view = placeholder.create_view(&wgpu::TextureViewDescriptor::default());
        let full_view = full_target.create_view(&wgpu::TextureViewDescriptor::default());
        let march_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render clouds march uniform"),
            size: std::mem::size_of::<MarchUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pipeline = |label: &str, entry: &str, format: wgpu::TextureFormat, samples: u32| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(label),
                        bind_group_layouts: &[Some(frame_bgl), Some(&plain_bgl)],
                        immediate_size: 0,
                    }),
                ),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_full"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let march_pipeline = pipeline(
            "sf-render clouds march pipeline",
            "fs_clouds",
            wgpu::TextureFormat::Rgba16Float,
            1,
        );
        let upsample = pipeline(
            "sf-render clouds upsample pipeline",
            "fs_clouds_upsample",
            wgpu::TextureFormat::Rgba16Float,
            1,
        );
        // The composite blends the deck's light over the sky: its own premultiplied colour plus
        // the sky kept where the deck is thin (`one - deck.a`).
        let composite = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render clouds composite pipeline"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("sf-render clouds composite layout"),
                    bind_group_layouts: &[Some(frame_bgl), Some(&plain_bgl)],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_full"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_clouds_composite"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::OVER,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            // The composite draws inside the main pass, which owns the depth attachment: it
            // tests nothing and writes nothing (the sky it blends over is behind everything).
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        Ok(CloudGpu {
            quality: std::sync::atomic::AtomicU8::new(match quality {
                CloudQuality::Off => 0,
                CloudQuality::Low => 1,
                CloudQuality::High => 2,
            }),
            march_view,
            placeholder_view,
            march_pipeline,
            full_view,
            upsample,
            composite,
            march_bgl,
            plain_bgl,
            march_uniform,
            depth_sampler,
            sampler,
            size: std::sync::atomic::AtomicU32::new((size.0 << 16) | size.1),
            target_format,
            samples,
            max_side,
            _textures: vec![march_target, full_target, placeholder],
        })
    }

    /// The march target's size.
    pub fn size(&self) -> (u32, u32) {
        self.size_now()
    }

    /// The quality setting in force.
    pub fn quality(&self) -> CloudQuality {
        self.quality_now()
    }

    /// Change the quality setting: the march's size follows the divisor. The uniform is a
    /// buffer in a bind group, so the size is written through it (the pass may be shared by
    /// the frame's `&self`).
    pub fn set_quality(&self, quality: CloudQuality, width: u32, height: u32) {
        let size = target_size(
            width.min(self.max_side),
            height.min(self.max_side),
            quality.divisor(),
        );
        self.quality
            .store(quality as u8, std::sync::atomic::Ordering::Relaxed);
        self.size.store(
            (size.0 << 16) | size.1.min(0xFFFF),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    /// The quality setting in force.
    fn quality_now(&self) -> CloudQuality {
        match self.quality.load(std::sync::atomic::Ordering::Relaxed) {
            0 => CloudQuality::Off,
            1 => CloudQuality::Low,
            _ => CloudQuality::High,
        }
    }

    /// The march's size now.
    fn size_now(&self) -> (u32, u32) {
        let v = self.size.load(std::sync::atomic::Ordering::Relaxed);
        (v >> 16, v & 0xFFFF)
    }

    /// `OPENFORCE_CLOUDS_DEBUG=n`: a measuring view of the composite (0 is the look).
    fn debug_mode() -> f32 {
        static MODE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
        *MODE.get_or_init(|| {
            std::env::var("OPENFORCE_CLOUDS_DEBUG")
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0.0)
        })
    }

    /// The frame's uniform: the march's size, the step count and whether the deck draws.
    fn uniform(&self, deck: bool, far: f32) -> MarchUniform {
        let size = self.size_now();
        let quality = self.quality_now();
        MarchUniform {
            size: [
                size.0 as f32,
                size.1 as f32,
                quality.steps() as f32,
                f32::from(u8::from(deck && quality.draws())),
            ],
            far: [far, Self::debug_mode(), 0.0, 0.0],
        }
    }

    /// Write the frame's uniform to the queue.
    pub fn write_uniform(&self, queue: &wgpu::Queue, deck: bool, far: f32) {
        queue.write_buffer(
            &self.march_uniform,
            0,
            bytemuck::bytes_of(&self.uniform(deck, far)),
        );
    }

    /// The bind group a pass reads: the scene's depth (`depth_view`, a single-sample view),
    /// the source texture and the frame's uniform.
    fn group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        depth_view: &wgpu::TextureView,
        source: &wgpu::TextureView,
        label: &str,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.march_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.depth_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// Draw the march into its own target (before the main pass), then upsample it to full
    /// resolution. `depth_view` is the scene's single-sample depth (the water's resolve).
    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_bind_group: &wgpu::BindGroup,
        depth_view: &wgpu::TextureView,
    ) {
        if !self.quality_now().draws() {
            return;
        }
        // The march reads the scene's depth and writes its own target; the target is never
        // bound as a resource beside itself (the upsample reads it in a later pass).
        // The march's group binds the scene's depth and a 1x1 placeholder for the colour slot
        // (the march samples no colour), so its own target is never a resource beside itself.
        let group = self.group(
            device,
            &self.march_bgl,
            depth_view,
            &self.placeholder_view,
            "sf-render clouds march",
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render clouds march"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.march_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.march_pipeline);
            pass.set_bind_group(0, frame_bind_group, &[]);
            pass.set_bind_group(1, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        let up = self.group(
            device,
            &self.plain_bgl,
            depth_view,
            &self.march_view,
            "sf-render clouds upsample",
        );
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sf-render clouds upsample"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.full_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    // The upsample's filter reads the march's own target, never its output:
                    // the load is a clear.
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.upsample);
        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_bind_group(1, &up, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Blend the deck over the sky in the main pass (the sky was drawn first; the deck adds its
    /// own light and hides the sky by its opacity). `scene_depth` is the frame's own resolved
    /// depth: the composite reads no depth (the upsample already did), so any single-sample view
    /// of it serves.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        scene_depth: &wgpu::TextureView,
    ) {
        if !self.quality_now().draws() {
            return;
        }
        let group = self.group(
            device,
            &self.plain_bgl,
            scene_depth,
            &self.full_view,
            "sf-render clouds composite",
        );
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(1, &group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The target format and sample count the pipelines were built for.
    pub fn matches(&self, format: wgpu::TextureFormat, samples: u32) -> bool {
        self.target_format == format && self.samples == samples
    }
}

/// The march target's size for a window and a quality, as the renderer asks it (a test hook).
pub fn size_for(width: u32, height: u32, quality: CloudQuality) -> (u32, u32) {
    target_size(width, height, quality.divisor())
}

/// The deck's shader source: the world's common module (the frame's own declaration, shared
/// with every world shader) followed by the deck's part.
pub fn source() -> String {
    format!("{}{CLOUD_WGSL}", crate::shaders::common_source())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// O5-37 (RENDER-11-CLOUDS): the composite runs inside the main pass with only the previous
    /// frame's depth to read; a depth mask there cut the last frame's silhouettes of moving
    /// objects out of the deck (flicker and smear round them). The look path of the composite
    /// reads no scene depth: the draw order (sky, deck, then everything else) does the occlusion.
    #[test]
    fn the_cloud_composite_masks_nothing_by_the_stale_depth() {
        let body = CLOUD_WGSL
            .split("fn fs_clouds_composite")
            .nth(1)
            .expect("the composite entry point");
        let debug_at = body.find("march.far.y > 0.5").expect("the debug branch");
        // The debug branch holds no nested block: its first closing brace ends it.
        let debug_end = debug_at + body[debug_at..].find('}').expect("its end");
        let look = format!("{}{}", &body[..debug_at], &body[debug_end..]);
        const DEPTH_READ: &str = "scene_distance(";
        let reads_depth = look.contains(DEPTH_READ);
        assert!(
            !reads_depth,
            "the composite's look path reads the scene depth again"
        );
        assert!(!look.contains("covered"), "a depth-covered mask is back");
        assert!(look.contains("return vec4<f32>(deck.rgb, opacity);"));
    }

    /// The WGSL body of a fragment entry point, up to the next entry point (or the end).
    fn entry_body(name: &str) -> &'static str {
        let body = CLOUD_WGSL
            .split(&format!("fn {name}("))
            .nth(1)
            .expect("the entry point");
        body.split("@fragment").next().unwrap_or(body)
    }

    /// CLOUD-1 (RENDER-11-01): the clouds glitched whenever the view turned. The march and its
    /// upsample ran after the main pass, so the composite blended the deck marched for the
    /// previous frame's camera and cut by the previous frame's depth: each silhouette against
    /// the sky trailed a cloud-free ghost across the turn. The march must run before the main
    /// pass, from the frame's own camera, and neither it nor the upsample may read a depth.
    #[test]
    fn the_deck_is_marched_for_the_frame_it_is_drawn_in() {
        const DEPTH_READ: &str = "scene_distance(";
        for entry in ["fs_clouds", "fs_clouds_upsample"] {
            assert!(
                !entry_body(entry).contains(DEPTH_READ),
                "{entry} reads the scene depth, which before the main pass is the last frame's"
            );
        }
        let gpu = include_str!("gpu.rs");
        let march = gpu
            .find("clouds.encode(device, &mut encoder")
            .expect("the march is encoded");
        let main_pass = gpu
            .find("label: Some(\"sf-render pass\")")
            .expect("the main pass");
        let composite = gpu
            .find("clouds.draw(device, &mut pass")
            .expect("the composite is drawn");
        assert!(
            march < main_pass && main_pass < composite,
            "the deck's march must be encoded before the main pass that composites it"
        );
        assert_eq!(
            gpu.matches("clouds.encode(").count(),
            1,
            "one march per frame"
        );
    }

    #[test]
    fn the_quality_setting_reads_its_names_and_keeps_the_default() {
        assert_eq!(CloudQuality::from_name("off"), CloudQuality::Off);
        assert_eq!(CloudQuality::from_name(" Low "), CloudQuality::Low);
        assert_eq!(CloudQuality::from_name("high"), CloudQuality::High);
        assert_eq!(CloudQuality::from_name("banana"), CloudQuality::High);
        assert_eq!(CloudQuality::default(), CloudQuality::High);
        assert_eq!(CloudQuality::Off.name(), "off");
        assert!(!CloudQuality::Off.draws());
        assert!(CloudQuality::Low.draws() && CloudQuality::High.draws());
    }

    #[test]
    fn the_march_is_half_or_a_quarter_of_the_window_and_never_empty() {
        assert_eq!(
            size_for(2560, 1440, CloudQuality::High),
            (1280, 720),
            "1440p at the default quality marches at 1280x720"
        );
        assert_eq!(size_for(2560, 1440, CloudQuality::Low), (640, 360));
        assert_eq!(size_for(8, 8, CloudQuality::Low), (16, 16));
        assert!(CloudQuality::High.steps() >= 16 && CloudQuality::High.steps() <= 32);
    }

    #[test]
    fn the_deck_shares_the_worlds_frame_and_density() {
        // The deck is built from the world's common module (one `Frame`, one density), so no
        // copy can drift: it must declare none of them again.
        let common = crate::shaders::COMMON_WGSL;
        for literal in [
            "struct Frame {",
            "const CLOUD_ALTITUDE: f32 = 140.0;",
            "const CLOUD_THICKNESS: f32 = 90.0;",
            "const CLOUD_NOISE_MEDIAN: f32 = 0.513;",
            "const CLOUD_COVER_SPREAD: f32 = 0.0605;",
            "fn cloud_shape(",
        ] {
            assert!(
                common.contains(literal),
                "the common module lacks {literal:?}"
            );
            assert!(
                !CLOUD_WGSL.contains(literal),
                "the deck redeclares {literal:?}"
            );
        }
        assert_eq!(CLOUD_ALTITUDE, 140.0);
        assert_eq!(CLOUD_THICKNESS, 90.0);
    }
}
