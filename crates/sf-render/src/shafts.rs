// SPDX-License-Identifier: GPL-3.0-or-later
//! The sun's glare: the original sky's `sky_sunblend` halo and its lens flares, faded by how much
//! of the sun the scene hides (RENDER-02-12, pinned against the engine's own rule).
//!
//! The engine draws no light shafts. Each frame its sky (`CDrwSky`) does this:
//! - **The visibility** (0x007AD030): only while the view axis lies within 60 degrees of the
//!   sun (`dot(forward, sun) >= 0.5`), nine rays from the eye to the sun billboard's four
//!   corners, four edge midpoints and centre are tested against the world; the share that
//!   gets through, `(9 - hits) / 9`, is kept. While it is above zero the "sun obstacles" are
//!   drawn into a 16 x 16 target (`kDrwTextureIdSunBlocker`) and reduced into a 1 x 1 one
//!   (`kDrwTextureIdSunBlendAlpha`), the covered share of the sun's own square.
//! - **The halo** (0x007B0020): `sky_sunblend` is drawn as a camera-facing billboard one unit
//!   along the sun's direction from the eye, `Sky:SetBlend(0.5, 255)`'s 0.5 across
//!   (`AtmoInit`; 0x007B04A0 stores size and strength), in the sun key's colour, with the ray
//!   share times the strength as its opacity and the 1 x 1 coverage texture in its second
//!   stage. Its material is mode 1 (additive), so the halo brightens whatever lies under it -
//!   the scene round the sun, not only the sky.
//! - **The lens flares** (the same function): each `Sky:LensflaresAdd(mesh, size, t, r, g, b,
//!   a)` (0x007AF2B0) is a `sky_lensflare` billboard (additive) at `sun + (forward - sun) * t`
//!   from the eye, `size` across, tinted `(r, g, b, a)`, at the ray share times the strength
//!   times the sun key's alpha.
//!
//! Ours keeps the engine's look with a screen-space measure of the same visibility:
//! 1. **The mask** (`vs_mask`/`fs_mask`, [`crate::shaders::object_source`]) draws every visible
//!    opaque object, tree, building, figure and the terrain white on black into a quarter-size
//!    target - the engine's sun obstacles. Its alpha test is the material's, so leaves leave
//!    leaf-shaped gaps.
//! 2. **The glare** (this file's `fs_glare`) reads the mask at the nine ray points across the
//!    sun's disc (each open or blocked) and its mean over a 4 x 4 grid of the disc (the
//!    coverage), and draws the halo and the flares from [`glare_atlas`] at their product.
//! 3. **The composite** adds the glare target over the scene after the opaque submeshes.
//!
//! The pass is on by default; `OPENFORCE_GODRAYS=0` switches it off (the variable keeps the
//! name the owner's settings know).

use crate::error::R;
use crate::gpu::blend_state;
use crate::math::{Mat4, Vec3};
use crate::scene::{Blend, TextureData, TexturePixels};

/// The mask and glare targets' divisor of the window (ours: a quarter is soft and cheap).
pub const SHAFT_DIVISOR: u32 = 4;

/// The view axis must lie within this cosine of the sun for the engine to test it at all
/// (0x007AD030: `dot(forward, sun) >= 0.5`, 60 degrees).
pub const GLARE_FACING: f32 = 0.5;
/// The halo's size across, at one unit from the eye (`Sky:SetBlend(0.5, 255)` in
/// `ConWeatherInit.lua`'s `AtmoInit`; 0x007B04A0 keeps it at `+0x324`).
pub const HALO_SIZE: f32 = 0.5;
/// The halo's strength, the opacity the ray share is scaled by (`SetBlend`'s 255 of 255, at
/// `+0x328`).
pub const HALO_STRENGTH: f32 = 1.0;
/// The sun billboard's half-size at one unit (600 units across at 9000, 0x007AF7D0; RENDER-08
/// rule 16): the disc the nine rays and the coverage grid sample.
pub const SUN_DISC_HALF: f32 = 300.0 / 9000.0;

/// One `Sky:LensflaresAdd` row: size across at one unit, the place along sun -> view axis, and
/// the tint (`0..=255`, alpha last).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flare {
    pub size: f32,
    pub along: f32,
    pub tint: [f32; 4],
}

/// `AtmoInit`'s four flares (`ConWeatherInit.lua`), in the order the script adds them.
pub const FLARES: [Flare; 4] = [
    Flare {
        size: 0.02,
        along: 0.5,
        tint: [100.0, 50.0, 0.0, 30.0],
    },
    Flare {
        size: 0.01,
        along: 0.8,
        tint: [100.0, 150.0, 50.0, 30.0],
    },
    Flare {
        size: 0.1,
        along: 1.5,
        tint: [100.0, 150.0, 50.0, 20.0],
    },
    Flare {
        size: 0.05,
        along: 1.7,
        tint: [50.0, 50.0, 150.0, 25.0],
    },
];

/// The halo's and the flare's textures, in the atlas's order.
pub const GLARE_TEXTURES: [&str; 2] = ["sky_sunblend", "sky_lensflare"];
/// One atlas tile's side, texels (the shipped art's own 256).
pub const GLARE_TILE: u32 = 256;

/// Whether the glare pass is armed at all. On by default (the owner's round-39 "Leave on");
/// `OPENFORCE_GODRAYS=0` turns it off.
pub fn shafts_enabled() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("OPENFORCE_GODRAYS").ok().as_deref() != Some("0"))
}

/// The sun's screen point, when the glare may be measured at all: the sun above the horizon, its
/// point in front of the camera and on the screen. `None` otherwise - the pass contributes
/// nothing (RENDER-01-24). The engine tests its rays against the world, so it can draw the halo
/// for a sun just outside the frame; ours measures the mask, which only knows the screen, and
/// draws nothing then (the owner's "bright light spot" in intro-cinematic flights that pass
/// near the morning sun without framing it).
pub fn screen_point(view_proj: &Mat4, eye: Vec3, sun_dir: Vec3) -> Option<[f32; 2]> {
    let sun = sun_dir.normalize_or(Vec3::Y);
    if sun.y <= 0.0 {
        return None;
    }
    let uv = project(view_proj, eye + sun.scale(2000.0))?;
    if !(0.0..=1.0).contains(&uv[0]) || !(0.0..=1.0).contains(&uv[1]) {
        return None;
    }
    Some(uv)
}

/// A world point's screen coordinates (`0..1`, y down), `None` behind the eye.
fn project(view_proj: &Mat4, point: Vec3) -> Option<[f32; 2]> {
    let clip = view_proj.transform_point4(point);
    if clip[3] <= 1e-3 {
        return None;
    }
    Some([clip[0] / clip[3] * 0.5 + 0.5, 0.5 - clip[1] / clip[3] * 0.5])
}

/// The glare pass's own uniform: where the billboards land on the screen this frame.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GlareUniform {
    /// The sun's screen point (xy) and the halo's half-size on the screen (zw, `0..1` units).
    pub sun: [f32; 4],
    /// The sun disc's half-size on the screen (xy), the strength (z), armed (w, 1 or 0).
    pub disc: [f32; 4],
    /// The sun key's colour and alpha (`0..=1`, the engine's encoded values).
    pub colour: [f32; 4],
    /// Each flare's screen point (xy) and half-size (zw); a zero size draws none.
    pub flare_at: [[f32; 4]; 4],
    /// Each flare's tint (`0..=1`, alpha last).
    pub flare_tint: [[f32; 4]; 4],
}

/// The billboard's screen centre and half-size for a camera-facing square `half` (world units)
/// at `point`, or a zero size when it is behind the eye.
fn billboard(view_proj: &Mat4, point: Vec3, half: f32, right: Vec3, up: Vec3) -> [f32; 4] {
    let (Some(c), Some(r), Some(u)) = (
        project(view_proj, point),
        project(view_proj, point + right.scale(half)),
        project(view_proj, point + up.scale(half)),
    ) else {
        return [0.0; 4];
    };
    let hx = ((r[0] - c[0]).powi(2) + (r[1] - c[1]).powi(2)).sqrt();
    let hy = ((u[0] - c[0]).powi(2) + (u[1] - c[1]).powi(2)).sqrt();
    [c[0], c[1], hx, hy]
}

/// This frame's glare: off unless the sun is on the screen (`screen_point`) and the view axis
/// faces it within the engine's 60 degrees ([`GLARE_FACING`]); else the halo and the flares at
/// the engine's places and sizes. `basis` is the camera's right, up and forward.
pub fn glare_uniform(
    view_proj: &Mat4,
    eye: Vec3,
    basis: (Vec3, Vec3, Vec3),
    sun_dir: Vec3,
    sun_colour: [f32; 4],
) -> GlareUniform {
    let (right, up, forward) = basis;
    let sun = sun_dir.normalize_or(Vec3::Y);
    let Some(point) = screen_point(view_proj, eye, sun) else {
        return GlareUniform::default();
    };
    if forward.dot(sun) < GLARE_FACING {
        return GlareUniform::default();
    }
    let halo = billboard(view_proj, eye + sun, HALO_SIZE * 0.5, right, up);
    let disc = billboard(view_proj, eye + sun, SUN_DISC_HALF, right, up);
    let mut out = GlareUniform {
        sun: [point[0], point[1], halo[2], halo[3]],
        disc: [disc[2], disc[3], HALO_STRENGTH, 1.0],
        colour: sun_colour,
        ..GlareUniform::default()
    };
    for (k, flare) in FLARES.iter().enumerate() {
        let at = sun + (forward - sun).scale(flare.along);
        if let (Some(slot), Some(tint)) = (out.flare_at.get_mut(k), out.flare_tint.get_mut(k)) {
            *slot = billboard(view_proj, eye + at, flare.size * 0.5, right, up);
            *tint = flare.tint.map(|c| c / 255.0);
        }
    }
    out
}

/// The halo's and the flare's textures side by side ([`GLARE_TEXTURES`]), resampled to
/// [`GLARE_TILE`] squares; a missing one is transparent. `None` when the install has neither.
pub fn glare_atlas(textures: [Option<&TextureData>; 2]) -> Option<TextureData> {
    if textures.iter().all(Option::is_none) {
        return None;
    }
    let side = GLARE_TILE as usize;
    let tiles: Vec<Vec<u8>> = textures
        .iter()
        .map(|t| {
            let source = t.and_then(|t| {
                let px = t.texels().ok()?;
                let (w, h) = (t.width as usize, t.height as usize);
                (w > 0 && h > 0 && px.len() >= w * h * 4).then(|| (px.into_owned(), w, h))
            });
            let mut tile = Vec::with_capacity(side * side * 4);
            for y in 0..side {
                for x in 0..side {
                    let texel = source.as_ref().and_then(|(px, w, h)| {
                        let i = ((y * h / side) * w + x * w / side) * 4;
                        px.get(i..i + 4)
                    });
                    tile.extend_from_slice(texel.unwrap_or(&[0, 0, 0, 0]));
                }
            }
            tile
        })
        .collect();
    let mut out = Vec::with_capacity(side * side * 4 * tiles.len());
    for y in 0..side {
        for tile in &tiles {
            out.extend_from_slice(tile.get(y * side * 4..(y + 1) * side * 4).unwrap_or(&[]));
        }
    }
    Some(TextureData {
        name: "glare_atlas".to_string(),
        width: GLARE_TILE * tiles.len() as u32,
        height: GLARE_TILE,
        pixels: TexturePixels::rgba(out),
        verdicts: None,
    })
}

const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

const SHAFT_WGSL: &str = r#"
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
    // The ground's sampling options (round 46): the triplanar switch (x), the scene's slope
    // band's bounds (y = the low normal-y, z = the high one, terrain::GroundBand); w unused.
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
    // The cloud deck: coverage, size, threshold, present. Declared here too: the frame uniform's
    // rows are positional, so a struct that skips a row reads every later row shifted (RENDER-01-17
    // read the shaft's on/off flag and sun point out of the effect lights until this lane).
    cloud_deck: vec4<f32>,
    // The map's one wind: direction (x, z), sway strength, -. Declared with the rows that follow
    // it: the frame uniform's rows are positional, so this struct must mirror the main one
    // exactly up to `shafts` or every later row is read shifted (RENDER-01-17 read the shaft's
    // on/off flag out of the effect lights; the round-33 wind/lighting merges grew the uniform
    // by `wind_gust`, `gushes`, the 8 light slots and `bounce`/`exposure`, which silently moved
    // this pass's own `shafts` row — RENDER-02-09).
    wind: vec4<f32>,
    wind_gust: vec4<f32>,
    gushes: array<vec4<f32>, 4>,
    light_pos: array<vec4<f32>, 16>,
    light_colour: array<vec4<f32>, 16>,
    bounce: vec4<f32>,
    exposure: vec4<f32>,
    shafts: vec4<f32>,
};
@group(0) @binding(0) var<uniform> frame: Frame;

struct Glare {
    sun: vec4<f32>,
    disc: vec4<f32>,
    colour: vec4<f32>,
    flare_at: array<vec4<f32>, 4>,
    flare_tint: array<vec4<f32>, 4>,
};
@group(1) @binding(0) var mask_tex: texture_2d<f32>;
@group(1) @binding(1) var mask_sampler: sampler;
@group(1) @binding(2) var glare_tex: texture_2d<f32>;
@group(1) @binding(3) var<uniform> glare: Glare;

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

// How open the scene is at a screen point: 1 where nothing is drawn (the sky), 0 behind an
// obstacle. Off the screen nothing is known to block it.
fn open_at(p: vec2<f32>) -> f32 {
    if (any(p < vec2<f32>(0.0)) || any(p > vec2<f32>(1.0))) {
        return 1.0;
    }
    return 1.0 - textureSampleLevel(mask_tex, mask_sampler, p, 0.0).r;
}

// The share of the sun the scene leaves visible (0x007AD030): the nine rays at the disc's
// corners, edge midpoints and centre, each through or blocked, times the obstacles' coverage
// of the disc (the 16 x 16 blocker reduced to 1 x 1; ours a 4 x 4 mean of the mask).
fn sun_seen() -> f32 {
    let c = glare.sun.xy;
    let h = glare.disc.xy;
    var rays = 0.0;
    for (var i = -1; i <= 1; i = i + 1) {
        for (var j = -1; j <= 1; j = j + 1) {
            rays = rays + step(0.5, open_at(c + vec2<f32>(f32(i), f32(j)) * h));
        }
    }
    var cover = 0.0;
    for (var i = 0; i < 4; i = i + 1) {
        for (var j = 0; j < 4; j = j + 1) {
            let o = (vec2<f32>(f32(i), f32(j)) + 0.5) * 0.5 - 1.0;
            cover = cover + open_at(c + o * h);
        }
    }
    return (rays / 9.0) * (cover / 16.0);
}

// One tile of the glare atlas (0 the halo, 1 the flare) over a screen billboard `at` (centre
// xy, half-size zw); nothing outside it.
fn billboard(p: vec2<f32>, at: vec4<f32>, tile: f32) -> vec4<f32> {
    if (at.z <= 0.0 || at.w <= 0.0) {
        return vec4<f32>(0.0);
    }
    let local = (p - at.xy) / (2.0 * at.zw) + vec2<f32>(0.5);
    if (any(local < vec2<f32>(0.0)) || any(local > vec2<f32>(1.0))) {
        return vec4<f32>(0.0);
    }
    let inset = clamp(local, vec2<f32>(0.004), vec2<f32>(0.996));
    return textureSampleLevel(glare_tex, mask_sampler, vec2<f32>((tile + inset.x) * 0.5, inset.y), 0.0);
}

// The engine adds the glare to the picture's encoded values. Ours adds into the linear scene, so
// the glare's amounts are added as they are: near the mid-tones a sky or a ground sits at, an
// encoded step and a linear one are about the same size (the slope of x^2.2 at 0.5..0.7 is
// 0.9..1.2), where decoding the amounts first would shrink the faint flares (30/255 of a
// 100/255 tint) to nothing.
@fragment
fn fs_glare(in: VsOut) -> @location(0) vec4<f32> {
    if (frame.shafts.w < 0.5 || glare.disc.w < 0.5) {
        return vec4<f32>(0.0);
    }
    let seen = sun_seen() * glare.disc.z;
    if (seen <= 0.0) {
        return vec4<f32>(0.0);
    }
    // The halo: `sky_sunblend` in the sun key's colour, additive (material mode 1).
    let halo = billboard(in.uv, glare.sun, 0.0);
    var light = halo.rgb * glare.colour.rgb * halo.a;
    // The flares: `sky_lensflare` in each row's tint, its alpha and the sun key's alpha.
    for (var k = 0; k < 4; k = k + 1) {
        let f = billboard(in.uv, glare.flare_at[k], 1.0);
        let tint = glare.flare_tint[k];
        light = light + f.rgb * tint.rgb * f.a * tint.a * glare.colour.a;
    }
    return vec4<f32>(light * seen, 1.0);
}

@group(0) @binding(0) var shaft_tex: texture_2d<f32>;
@group(0) @binding(1) var shaft_sampler: sampler;

@fragment
fn fs_composite(in: VsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(shaft_tex, shaft_sampler, in.uv, 0.0);
}
"#;

/// The glare pass: the mask target, the glare target and their pipelines.
pub struct ShaftGpu {
    pub mask_view: wgpu::TextureView,
    pub mask_pipeline: wgpu::RenderPipeline,
    shaft_view: wgpu::TextureView,
    pub shaft_pipeline: wgpu::RenderPipeline,
    pub shaft_bind_group: wgpu::BindGroup,
    glare_buffer: wgpu::Buffer,
    composite: wgpu::RenderPipeline,
    composite_bind_group: wgpu::BindGroup,
    size: (u32, u32),
    /// Kept alive for the views and bind groups that reference them.
    _textures: Vec<wgpu::Texture>,
    _sampler: wgpu::Sampler,
}

/// The mask and shaft targets' size for a window (never zero).
pub fn target_size(width: u32, height: u32) -> (u32, u32) {
    (
        (width / SHAFT_DIVISOR).max(32),
        (height / SHAFT_DIVISOR).max(32),
    )
}

impl ShaftGpu {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        glare_art: Option<&TextureData>,
        frame_bgl: &wgpu::BindGroupLayout,
        material_bgl: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
        vertex_layout: &wgpu::VertexBufferLayout<'_>,
        instance_layout: &wgpu::VertexBufferLayout<'_>,
        target_format: wgpu::TextureFormat,
        samples: u32,
        width: u32,
        height: u32,
    ) -> R<ShaftGpu> {
        let size = target_size(width, height);
        let make = |label: &str| {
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
                format: TARGET_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let mask = make("sf-render godray mask");
        let shaft = make("sf-render godrays");
        let mask_view = mask.create_view(&wgpu::TextureViewDescriptor::default());
        let shaft_view = shaft.create_view(&wgpu::TextureViewDescriptor::default());
        let mask_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render godray mask pipeline"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("sf-render godray mask layout"),
                    bind_group_layouts: &[Some(frame_bgl), Some(material_bgl)],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_mask"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(vertex_layout.clone()), Some(instance_layout.clone())],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_mask"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render godray shader"),
            source: wgpu::ShaderSource::Wgsl(SHAFT_WGSL.into()),
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render godray sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let texture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render godray texture layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        // The glare's own inputs: the mask, the halo/flare atlas and this frame's billboards.
        let glare_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render glare layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<GlareUniform>() as u64,
                        ),
                    },
                    count: None,
                },
            ],
        });
        let atlas = crate::environment::linear_texture(
            device,
            queue,
            "sf-render glare atlas",
            glare_art,
            [0, 0, 0, 0],
        );
        let atlas_view = atlas.create_view(&wgpu::TextureViewDescriptor::default());
        let glare_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render glare"),
            size: std::mem::size_of::<GlareUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shaft_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render glare inputs"),
            layout: &glare_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&mask_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: glare_buffer.as_entire_binding(),
                },
            ],
        });
        let shaft_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render godray pipeline"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("sf-render godray layout"),
                    bind_group_layouts: &[Some(frame_bgl), Some(&glare_bgl)],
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
                entry_point: Some("fs_glare"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let composite_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render godray composite"),
            layout: &texture_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&shaft_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let composite = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render godray composite pipeline"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("sf-render godray composite pipeline layout"),
                    bind_group_layouts: &[Some(&texture_bgl)],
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
                entry_point: Some("fs_composite"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(blend_state(Blend::Additive)),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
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
        Ok(ShaftGpu {
            mask_view,
            mask_pipeline,
            shaft_view,
            shaft_pipeline,
            shaft_bind_group,
            glare_buffer,
            composite,
            composite_bind_group,
            size,
            _textures: vec![mask, shaft, atlas],
            _sampler: sampler,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Hand the pass this frame's billboards ([`glare_uniform`]).
    pub fn update(&self, queue: &wgpu::Queue, glare: &GlareUniform) {
        queue.write_buffer(&self.glare_buffer, 0, bytemuck::bytes_of(glare));
    }

    /// Draw the glare into its target (the mask has been drawn already).
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, frame_bind_group: &wgpu::BindGroup) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sf-render godrays"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.shaft_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.shaft_pipeline);
        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_bind_group(1, &self.shaft_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Add the shafts over the scene (after the opaque submeshes).
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(0, &self.composite_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_targets_are_a_quarter_of_the_window_and_never_empty() {
        assert_eq!(target_size(1280, 720), (320, 180));
        assert_eq!(target_size(3840, 2160), (960, 540));
        assert_eq!(target_size(8, 8), (32, 32));
    }

    /// A camera at `eye` looking at `target`, with its basis and view-projection.
    fn camera(eye: Vec3, target: Vec3) -> (Mat4, (Vec3, Vec3, Vec3)) {
        let forward = (target - eye).normalize_or(Vec3::new(0.0, 0.0, 1.0));
        let right = Vec3::Y
            .cross(forward)
            .normalize_or(Vec3::new(1.0, 0.0, 0.0));
        let up = forward.cross(right);
        let vp = Mat4::perspective_lh(0.9, 16.0 / 9.0, 0.5, 30_000.0)
            * Mat4::look_at(eye, target, Vec3::Y);
        (vp, (right, up, forward))
    }

    #[test]
    fn the_halo_sits_on_the_sun_at_the_engines_size() {
        // RENDER-02-12: `Sky:SetBlend(0.5, 255)` - the halo is 0.5 across one unit along the
        // sun, so its half-size on the screen is the projection of a 0.25 tangent.
        let eye = Vec3::new(0.0, 20.0, 0.0);
        let sun = Vec3::new(0.866_025_4, 0.5, 0.0);
        let (vp, basis) = camera(eye, eye + sun.scale(10.0));
        let g = glare_uniform(&vp, eye, basis, sun, [1.0, 0.9, 0.7, 1.0]);
        assert_eq!(g.disc[3], 1.0, "armed facing the sun");
        assert!(
            (g.sun[0] - 0.5).abs() < 1e-3 && (g.sun[1] - 0.5).abs() < 1e-3,
            "{g:?}"
        );
        // fov_y 0.9: tan(0.45) = 0.483, so 0.25 is 0.259 of the half-height, 0.129 of the height.
        let expect_y = 0.25 / (0.45f32).tan() * 0.5;
        assert!(
            (g.sun[3] - expect_y).abs() < 2e-3,
            "{} vs {expect_y}",
            g.sun[3]
        );
        // The disc the rays sample is the sun billboard's (300 at 9000).
        let disc_y = SUN_DISC_HALF / (0.45f32).tan() * 0.5;
        assert!(
            (g.disc[1] - disc_y).abs() < 1e-3,
            "{} vs {disc_y}",
            g.disc[1]
        );
        assert_eq!(g.colour, [1.0, 0.9, 0.7, 1.0]);
    }

    #[test]
    fn the_flares_run_from_the_sun_through_the_view_axis() {
        // 0x007B0020: a flare sits at `sun + (forward - sun) * t`: t < 1 between the sun and
        // the screen centre, t > 1 past the centre, on the far side of it.
        let eye = Vec3::new(0.0, 20.0, 0.0);
        let sun = Vec3::new(0.866_025_4, 0.5, 0.0);
        // Aim a little right of and below the sun, so the line is not degenerate.
        let aim = Vec3::new(0.95, 0.25, 0.2).normalize_or(Vec3::new(1.0, 0.0, 0.0));
        let (vp, basis) = camera(eye, eye + aim.scale(10.0));
        let g = glare_uniform(&vp, eye, basis, sun, [1.0; 4]);
        assert_eq!(g.disc[3], 1.0);
        let (sx, sy) = (g.sun[0] - 0.5, g.sun[1] - 0.5);
        for (k, flare) in FLARES.iter().enumerate() {
            let at = g.flare_at[k];
            assert!(at[2] > 0.0, "flare {k} drawn");
            let (fx, fy) = (at[0] - 0.5, at[1] - 0.5);
            // On the line through the sun's point and the centre ...
            let cross = sx * fy - sy * fx;
            assert!(cross.abs() < 2e-3, "flare {k} off the line: {cross}");
            // ... on the sun's side before t = 1 and the far side after it.
            let side = sx * fx + sy * fy;
            assert_eq!(side > 0.0, flare.along < 1.0, "flare {k}: {side}");
            assert_eq!(g.flare_tint[k], flare.tint.map(|c| c / 255.0));
        }
    }

    #[test]
    fn the_glare_is_off_beyond_sixty_degrees_from_the_sun() {
        // 0x007AD030 tests the sun only for `dot(forward, sun) >= 0.5`. A wide view that frames
        // the sun 65 degrees off its axis keeps it on the screen, but draws no glare.
        let eye = Vec3::new(0.0, 20.0, 0.0);
        let sun = Vec3::new(0.0, 0.906_307_8, 0.422_618_3); // 65 degrees above the horizon, +z
        let forward = Vec3::new(0.0, 0.0, 1.0);
        let right = Vec3::Y
            .cross(forward)
            .normalize_or(Vec3::new(1.0, 0.0, 0.0));
        let up = forward.cross(right);
        let vp = Mat4::perspective_lh(2.6, 1.0, 0.5, 30_000.0)
            * Mat4::look_at(eye, eye + forward.scale(10.0), Vec3::Y);
        assert!(screen_point(&vp, eye, sun).is_some(), "the sun is framed");
        let g = glare_uniform(&vp, eye, (right, up, forward), sun, [1.0; 4]);
        assert_eq!(g, GlareUniform::default());
        // And the shader keeps the engine's measure: nine rays times the obstacles' coverage.
        assert!(SHAFT_WGSL.contains("return (rays / 9.0) * (cover / 16.0);"));
    }

    #[test]
    fn the_glare_atlas_puts_the_halo_left_and_the_flare_right() {
        let tex = |v: u8| TextureData {
            name: String::new(),
            width: 2,
            height: 2,
            pixels: TexturePixels::rgba(vec![v; 16]),
            verdicts: None,
        };
        let (halo, flare) = (tex(200), tex(50));
        let atlas = glare_atlas([Some(&halo), Some(&flare)]).unwrap();
        assert_eq!((atlas.width, atlas.height), (2 * GLARE_TILE, GLARE_TILE));
        let px = atlas.rgba8().unwrap();
        assert_eq!(px[0], 200);
        assert_eq!(px[(GLARE_TILE as usize) * 4], 50);
        let lone = glare_atlas([None, Some(&flare)]).unwrap();
        assert_eq!(lone.rgba8().unwrap()[0..4], [0, 0, 0, 0]);
        assert!(glare_atlas([None, None]).is_none());
    }

    /// The top-level field names of a `struct Frame { ... };` block, in order.
    pub(crate) fn frame_rows(wgsl: &str) -> Vec<String> {
        let start = wgsl.find("struct Frame {").expect("a Frame struct");
        let body = &wgsl[start..];
        let end = body.find("};").expect("the struct's end");
        body[..end]
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.starts_with("//") || line.is_empty() || line.starts_with("struct") {
                    return None;
                }
                let name = line.split(':').next()?.trim();
                (!name.is_empty()).then(|| name.to_string())
            })
            .collect()
    }

    #[test]
    fn the_shaft_frame_declares_every_row_the_uniform_writes() {
        // The frame uniform's rows are positional: this pass's own `Frame` copy must mirror the
        // main one exactly up to `shafts`, or every later row is read shifted. vis-r26 added
        // `cloud_deck`/`wind` and round 33 added `wind_gust`, `gushes`, the 8 light slots and
        // `bounce`/`exposure`; each time this copy fell behind and the pass silently read an
        // effect light's position instead of its own `shafts` row (RENDER-01-17, RENDER-02-09).
        // The order is checked, not just the presence of a few names.
        let main = frame_rows(crate::shaders::COMMON_WGSL);
        let shafts = frame_rows(SHAFT_WGSL);
        assert_eq!(
            shafts.last().map(String::as_str),
            Some("shafts"),
            "the shaft copy must end at its own row"
        );
        assert_eq!(
            shafts,
            main.get(..shafts.len())
                .map(<[String]>::to_vec)
                .unwrap_or_default(),
            "the shaft frame must mirror the main uniform row for row up to `shafts`"
        );
    }

    #[test]
    fn the_pass_runs_only_for_a_sun_on_the_screen() {
        // RENDER-01-24: the feed's sun point is None behind the camera or off the screen, so the
        // pass contributes nothing there. The camera looks level towards +z; the sun stands in
        // the x/y plane (east), 30 degrees up.
        let eye = Vec3::new(0.0, 20.0, 0.0);
        let sun = Vec3::new(0.866_025_4, 0.5, 0.0);
        let vp = |target: Vec3| {
            Mat4::perspective_lh(0.9, 16.0 / 9.0, 0.5, 30_000.0)
                * Mat4::look_at(eye, target, Vec3::Y)
        };
        // Framed: looking along the sun's own direction puts its point at the frame centre.
        let uv = screen_point(&vp(eye + sun.scale(10.0)), eye, sun).expect("the sun is framed");
        assert!((0.4..0.6).contains(&uv[0]), "{uv:?}");
        assert!((0.4..0.6).contains(&uv[1]), "{uv:?}");
        // Behind the camera: looking away from the sun, the pass contributes nothing.
        assert_eq!(screen_point(&vp(eye - sun.scale(10.0)), eye, sun), None);
        // Off-screen: the camera aims far below the sun; the point falls above the top edge.
        let ground = Vec3::new(sun.x, -0.5, 0.0).normalize_or(Vec3::Y);
        assert_eq!(screen_point(&vp(eye + ground.scale(10.0)), eye, sun), None);
        // Off-screen side: the camera aims past the sun's azimuth.
        let aside = Vec3::new(0.0, 0.2, 1.0).normalize_or(Vec3::Y);
        assert_eq!(screen_point(&vp(eye + aside.scale(10.0)), eye, sun), None);
        // Below the horizon (night): no sun at all.
        assert_eq!(
            screen_point(&vp(eye + sun.scale(10.0)), eye, Vec3::new(sun.x, -0.5, 0.0)),
            None
        );
        // The glare's own uniform is unarmed there too, so the pass draws nothing even if the
        // frame row upstream ever drifts again.
        let basis = |target: Vec3| {
            let forward = (target - eye).normalize_or(Vec3::new(0.0, 0.0, 1.0));
            let right = Vec3::Y
                .cross(forward)
                .normalize_or(Vec3::new(1.0, 0.0, 0.0));
            (right, forward.cross(right), forward)
        };
        let target = eye - sun.scale(10.0);
        let g = glare_uniform(&vp(target), eye, basis(target), sun, [1.0; 4]);
        assert_eq!(g.disc[3], 0.0);
        assert!(SHAFT_WGSL.contains("frame.shafts.w < 0.5 || glare.disc.w < 0.5"));
    }
}
