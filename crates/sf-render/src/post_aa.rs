// SPDX-License-Identifier: GPL-3.0-or-later
//! Post-process anti-aliasing and sharpening (ours, V-10, owner 2026-12-06, `docs/PLAN.md` D19;
//! the rule is `docs/spec/RENDER-01.md` RENDER-01-R28-visaa31-1).
//!
//! The original has no post-AA and no sharpening: it draws with the D3D9 default (`ShadowType 2`,
//! `Filtering 4`, no MSAA; `classic.rs`) and edges stair-step. OpenForce may modernise its picture
//! (D19), so the present chain gets two **history-free** resolves instead of Temporal AA, which
//! ghosts on the RTS camera's whole-cell snaps.
//!
//! ## Anti-aliasing: FXAA
//!
//! Timothy Lottes' FXAA - fast anti-aliasing in one pass (NVIDIA, 2009, and the FXAA 3.x
//! whitepaper, 2011). Its published description in our words:
//!
//! 1. **Luma edge test.** A pixel whose four neighbours have almost the same brightness is not on
//!    an edge and is copied unchanged; this is what makes the pass cheap (most pixels of a frame
//!    are flat).
//! 2. **Edge orientation.** A pair of Sobel operators (a 1-2-1 difference across each axis over
//!    three lines) says whether the edge runs more horizontally or vertically; the two strengths
//!    are compared and the larger one wins.
//! 3. **Edge search.** Along the edge the brightness on the pixel's side of the edge is followed
//!    until it crosses the local average: that crossing is where the edge line leaves this pixel's
//!    cross-section. Doing it both ways gives the two distances `d1` and `d2`, and the pixel's
//!    sub-pixel coverage follows from how far apart they are.
//! 4. **Blend.** The pixel is mixed with the colour found across the edge by that coverage; a
//!    pixel that is fully on one side (asymmetric distances) is left alone, so no edge is smeared
//!    into the surface behind it.
//!
//! This is our own WGSL written from that description - no shader source is copied - and the
//! arithmetic of the coverage is derived here rather than transcribed. The edge's perpendicular
//! offset from the pixel's centre is `delta`, and following the edge a distance `k` texels moves
//! it by `k * sin(theta)`, where `theta` is the angle between the edge and the search line. The
//! search stops where the offset reaches half a pixel, so `d = (0.5 -+ delta) / sin(theta)`; adding
//! the two crossings gives `sin(theta) = 1 / (d1 + d2)` and their difference gives
//! `|delta| = 0.5 * |d2 - d1| / (d1 + d2)`. The minority area of a unit pixel cut by a line is
//! `0.5 - |delta|` to first order, which is the blend:
//! `cover = 0.5 * (1 - |d2 - d1| / (d1 + d2))`, and a pixel is only a crossing pixel when both
//! crossings were found inside the search's reach.
//!
//! ## Sharpening: contrast-adaptive, CAS-style
//!
//! AMD's FidelityFX Contrast Adaptive Sharpening (GPUOpen, 2019; the idea is also Holger
//! Dammertz' adaptive sharpen). Its published description in our words: an unsharp mask whose
//! strength follows the **local contrast** - a flat, soft area (a magnified texture, an upscaled
//! frame) is sharpened fully because nothing there can halo, while a high-contrast edge is
//! sharpened less, because that is where an unsharp mask would ring. Our form:
//!
//! * the local low and high of the four cross neighbours bound the pixel (`lo`, `hi`);
//! * the adaptive gain is `sqrt(min(lo, 1 - hi) / hi)` per channel - near 1 in a soft area, near 0
//!   at a hard edge - in the perceptual (display) domain, where the published amount is measured;
//! * the mask is `(C + w * (N + S + E + W)) / (1 + 4w)` with the negative weight
//!   `w = -gain / (8 - 3 * gain)`, mixed in by the setting's strength;
//! * the result is **clamped to `[lo, hi]`**, so no pixel of an edge is pushed beyond what its own
//!   neighbourhood already holds: a building against the sky cannot grow a bright or dark rim,
//!   which is the halo the crop at 4x proves absent.
//!
//! ## Where it runs
//!
//! Both run on the **scene** image, after every other post stage of the frame (bloom and the
//! tonemap included, when they land) and **before the HUD is drawn**
//! (`live_window::RenderHost::frame`): the HUD, its text and its art are composited over the
//! resolved picture, so the interface is never blurred nor sharpened. The passes read whatever
//! the frame really wrote - the 8-bit sRGB target or the linear `Rgba16Float` HDR one - because
//! both hold light in linear units by the time a shader samples them, and both effects are
//! computed in a perceptual (square-root) domain, where the eye reads sharpness.
//!
//! Anti-aliasing composes with MSAA: MSAA resolves *geometry* coverage before the passes, FXAA
//! then smooths what the resolve still leaves stepped (a shallow roof line, a fence, a foliage
//! cut-out's outline, a specular highlight). Both can be on. With MSAA off
//! (`OPENFORCE_MSAA=off`) the pass is the only anti-aliasing the frame gets.
//!
//! Both are off by default: off is the original's look, so every SF1 golden capture stays
//! byte-identical while the settings are off, and no texture or pipeline of this module is even
//! created.

use crate::gpu::GpuContext;

/// The `Graphic.PostAA` setting: what the present chain does to the scene's edges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Preset {
    /// The original's look, and every golden's: the pass does not run.
    #[default]
    Off,
    /// The FXAA quality preset (12-texel search reach, luma edges, the sub-pixel blend above).
    Fxaa,
}

impl Preset {
    /// The setting's stored value (`Graphic.PostAA`): 0 off, 1 FXAA.
    pub const fn from_setting(value: i32) -> Preset {
        match value {
            1 => Preset::Fxaa,
            _ => Preset::Off,
        }
    }

    /// The value stored in `Graphic.PostAA`.
    pub const fn setting(self) -> i32 {
        match self {
            Preset::Off => 0,
            Preset::Fxaa => 1,
        }
    }

    /// The spelling of the setting's value (`OPENFORCE_POSTAA`, the run log, a scenario step).
    pub const fn name(self) -> &'static str {
        match self {
            Preset::Off => "off",
            Preset::Fxaa => "fxaa",
        }
    }

    /// The preset from its spelling (case-insensitive).
    pub fn parse(text: &str) -> Option<Preset> {
        let text = text.trim();
        [Preset::Off, Preset::Fxaa]
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(text))
    }

    /// Whether the pass runs at all.
    pub const fn is_on(self) -> bool {
        !matches!(self, Preset::Off)
    }
}

/// The `Graphic.Sharpness` setting: how much the contrast-adaptive sharpen adds back.
///
/// Deliberately subtle: the original's soft magnified textures are part of its look, so the
/// strongest level is still under the CAS description's own full amount.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sharpness {
    /// The original's look: the pass does not run.
    #[default]
    Off,
    /// A third of the mask: the crispness FXAA takes back, nothing more.
    Low,
    /// Two thirds: for a 4K frame of magnified textures.
    High,
}

impl Sharpness {
    /// The setting's stored value (`Graphic.Sharpness`): 0 off, 1 low, 2 high.
    pub const fn from_setting(value: i32) -> Sharpness {
        match value {
            1 => Sharpness::Low,
            n if n >= 2 => Sharpness::High,
            _ => Sharpness::Off,
        }
    }

    /// The value stored in `Graphic.Sharpness`.
    pub const fn setting(self) -> i32 {
        match self {
            Sharpness::Off => 0,
            Sharpness::Low => 1,
            Sharpness::High => 2,
        }
    }

    /// The share of the contrast-adaptive mask the pass mixes in (0 for off).
    pub const fn amount(self) -> f32 {
        match self {
            Sharpness::Off => 0.0,
            Sharpness::Low => 1.0 / 3.0,
            Sharpness::High => 2.0 / 3.0,
        }
    }

    /// The spelling of the setting's value (`OPENFORCE_SHARPNESS`, a scenario step).
    pub const fn name(self) -> &'static str {
        match self {
            Sharpness::Off => "off",
            Sharpness::Low => "low",
            Sharpness::High => "high",
        }
    }

    /// The level from its spelling (case-insensitive).
    pub fn parse(text: &str) -> Option<Sharpness> {
        let text = text.trim();
        [Sharpness::Off, Sharpness::Low, Sharpness::High]
            .into_iter()
            .find(|s| s.name().eq_ignore_ascii_case(text))
    }

    /// Whether the pass runs at all.
    pub const fn is_on(self) -> bool {
        !matches!(self, Sharpness::Off)
    }
}

/// The passes' WGSL. `Params.texel` is `(1/width, 1/height, sharpen amount, 0)` of the source.
pub const POST_AA_WGSL: &str = r#"
struct Params {
    texel: vec4<f32>,
};

@group(0) @binding(0) var t_scene: texture_2d<f32>;
@group(0) @binding(1) var s_scene: sampler;
@group(0) @binding(2) var<uniform> params: Params;

// The brightness the eye weighs: green most, and the light encoded perceptually (an sRGB
// target's transfer is close to a square root, which is what this mirrors on both targets).
fn luma(rgb: vec3<f32>) -> f32 {
    let display = sqrt(max(rgb, vec3<f32>(0.0)));
    return dot(display, vec3<f32>(0.299, 0.587, 0.114));
}

// The scene's light as the display domain the sharpen's amounts are measured in.
fn display(rgb: vec3<f32>) -> vec3<f32> {
    return sqrt(max(rgb, vec3<f32>(0.0)));
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    return vec4<f32>(corners[index], 0.0, 1.0);
}

// ----- anti-aliasing (FXAA) ---------------------------------------------------------------------

// The quality preset's reach: eight taps out to twelve texels, the far ones spaced wider
// (a shallow edge needs the long reach; the first taps must still land on a pixel).
const STEPS: i32 = 8;
// Below this local brightness span the pixel is treated as flat. The quality preset's
// low-contrast cut, in the same perceptual units `luma` returns.
const EDGE_MIN: f32 = 0.026;
// Where the edge has not crossed within the reach, the pixel is not on a stair-step.
const FAR: f32 = 13.0;

// The distance along `along` (in texels) at which the brightness crosses `mid`, walking out from
// the pixel; `FAR` when it does not within the reach. The crossing is interpolated between the two
// taps that straddle it, so the distance is sub-texel (that is what makes the coverage smooth).
fn crossing(
    uv: vec2<f32>,
    along: vec2<f32>,
    side: f32,
    mid: f32,
    centre_luma: f32,
) -> f32 {
    var reach = array<f32, 8>(1.0, 2.0, 3.0, 4.0, 6.0, 8.0, 10.0, 12.0);
    var last_at = 0.0;
    var last_luma = centre_luma;
    for (var i = 0; i < STEPS; i = i + 1) {
        let at = reach[i];
        let l = luma(textureSampleLevel(t_scene, s_scene, uv + along * at, 0.0).rgb);
        if ((l - mid) * side <= 0.0) {
            let denom = l - last_luma;
            let t = select(0.5, (mid - last_luma) / denom, abs(denom) > 1e-6);
            return last_at + (at - last_at) * clamp(t, 0.0, 1.0);
        }
        last_at = at;
        last_luma = l;
    }
    return FAR;
}

@fragment
fn fs_aa(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = params.texel.xy;
    let uv = at.xy * texel;
    let centre = textureSampleLevel(t_scene, s_scene, uv, 0.0).rgb;
    let l_m = luma(centre);
    let n = textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(0.0, -texel.y), 0.0).rgb;
    let s = textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(0.0, texel.y), 0.0).rgb;
    let e = textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(texel.x, 0.0), 0.0).rgb;
    let w = textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(-texel.x, 0.0), 0.0).rgb;
    let l_n = luma(n);
    let l_s = luma(s);
    let l_e = luma(e);
    let l_w = luma(w);
    let lo = min(min(min(l_n, l_s), min(l_e, l_w)), l_m);
    let hi = max(max(max(l_n, l_s), max(l_e, l_w)), l_m);
    if (hi - lo < EDGE_MIN) {
        return vec4<f32>(centre, 1.0);
    }
    // A pixel that is the brightest or darkest of its cross is a resolved feature - a wire, a lit
    // window in a dark wall, a leaf against the sky - not a stair-step: leave it.
    if (l_m > max(max(l_n, l_s), max(l_e, l_w)) || l_m < min(min(l_n, l_s), min(l_e, l_w))) {
        return vec4<f32>(centre, 1.0);
    }
    // The orientation: the change across x and across y, each a Sobel operator over the corners
    // and the middle of the two sides it separates.
    let nw = luma(textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(-texel.x, -texel.y), 0.0).rgb);
    let ne = luma(textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(texel.x, -texel.y), 0.0).rgb);
    let sw = luma(textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(-texel.x, texel.y), 0.0).rgb);
    let se = luma(textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(texel.x, texel.y), 0.0).rgb);
    let across_x = (nw + 2.0 * l_w + sw) - (ne + 2.0 * l_e + se);
    let across_y = (nw + 2.0 * l_n + ne) - (sw + 2.0 * l_s + se);
    // A large change across x is a vertical edge, so the search runs along y (and the other way).
    let vertical_edge = abs(across_x) > abs(across_y);
    let along = select(vec2<f32>(0.0, texel.y), vec2<f32>(texel.x, 0.0), vertical_edge);
    // The edge's local average: the two neighbours the edge lies between, not all four (a
    // diagonal step has one neighbour on each side of it).
    let mid = select(0.5 * (l_e + l_w), 0.5 * (l_n + l_s), vertical_edge);
    let side = select(-1.0, 1.0, l_m > mid);
    let d_pos = crossing(uv, along, side, mid, l_m);
    let d_neg = crossing(uv, -along, side, mid, l_m);
    // The edge was not met within the reach in either direction: this pixel is deep inside one
    // of the two surfaces and must stay as it is.
    if (d_pos >= FAR && d_neg >= FAR) {
        return vec4<f32>(centre, 1.0);
    }
    var cover: f32;
    var other: vec3<f32>;
    if (d_pos >= FAR || d_neg >= FAR) {
        // The edge runs past this pixel on one side only: it is a corner of a steep (45 degrees
        // and up) stair-step, which the raster assigned wholly to one side. A short blend with
        // the pixel across the edge resolves the stair; deeper inside the surface the crossing
        // is farther away and the blend goes to nothing.
        let near = min(d_pos, d_neg);
        cover = 0.5 * clamp((2.0 - near) / 1.5, 0.0, 1.0);
        let step = select(-along, along, d_pos < d_neg);
        other = textureSampleLevel(t_scene, s_scene, uv + step * near, 0.0).rgb;
    } else {
        // The edge runs through this pixel's cross-section on both sides (a shallow edge): the
        // minority coverage the module doc derives, 0.5 at the centre and 0 at the sides.
        cover = clamp(0.5 * (1.0 - abs(d_pos - d_neg) / (d_pos + d_neg)), 0.0, 0.5);
        let across = select(-along, along, d_pos <= d_neg);
        other = textureSampleLevel(t_scene, s_scene, uv + across * min(d_pos, d_neg), 0.0).rgb;
    }
    if (cover <= 0.0) {
        return vec4<f32>(centre, 1.0);
    }
    let mixed = mix(centre, other, cover);
    return vec4<f32>(mixed, 1.0);
}

// ----- sharpening (contrast-adaptive, CAS-style) ------------------------------------------------

@fragment
fn fs_sharpen(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = params.texel.xy;
    let strength = params.texel.z;
    let uv = at.xy * texel;
    let centre = textureSampleLevel(t_scene, s_scene, uv, 0.0).rgb;
    // The work is done in the display domain, where the eye reads sharpness and where the
    // published amount is measured; the target wants light, so the square is taken back below.
    let c = display(centre);
    let n = display(textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(0.0, -texel.y), 0.0).rgb);
    let s = display(textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(0.0, texel.y), 0.0).rgb);
    let e = display(textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(texel.x, 0.0), 0.0).rgb);
    let w = display(textureSampleLevel(t_scene, s_scene, uv + vec2<f32>(-texel.x, 0.0), 0.0).rgb);
    let lo = min(min(n, s), min(e, w));
    let hi = max(max(n, s), max(e, w));
    // The adaptive gain: near 1 in a soft, flat area (a magnified texture), near 0 where the
    // neighbours already span a hard edge - the contrast-adaptive part of the published rule.
    let gain = sqrt(clamp(min(lo, vec3<f32>(1.0) - hi) / max(hi, vec3<f32>(1e-4)), vec3<f32>(0.0), vec3<f32>(1.0)));
    let weight = -gain / (vec3<f32>(8.0) - 3.0 * gain);
    let masked = (c + weight * (n + s + e + w)) / (vec3<f32>(1.0) + 4.0 * weight);
    // Never beyond what the neighbourhood already holds: that is what forbids a halo.
    let held = clamp(masked, min(lo, c), max(hi, c));
    let out = mix(c, held, strength);
    return vec4<f32>(out * out, 1.0);
}
"#;

/// The two full-screen resolves of a frame's scene image: FXAA and the contrast-adaptive sharpen.
///
/// It also owns the images the frame is drawn through while either setting is on
/// ([`PostChain::source`]): the scene cannot resolve itself in place, so the frame's last scene
/// pass writes this chain's first image and the chain writes the frame's real target from it.
pub struct PostChain {
    aa_pipeline: wgpu::RenderPipeline,
    sharpen_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    /// The scene image the frame draws into while the chain is on.
    texture: wgpu::Texture,
    source: wgpu::TextureView,
    /// The image between the two passes, used only while both settings are on.
    second_texture: wgpu::Texture,
    second: wgpu::TextureView,
    bind_source: wgpu::BindGroup,
    bind_second: wgpu::BindGroup,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
}

impl PostChain {
    /// Build the passes for images of `format` at `width x height`.
    pub fn new(
        context: &GpuContext,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> PostChain {
        let device = &context.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render post-AA"),
            source: wgpu::ShaderSource::Wgsl(POST_AA_WGSL.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render post-AA layout"),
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
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render post-AA pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |label: &'static str, entry: &'static str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render post-AA sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render post-AA texel"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (texture, source) = scene_target(device, format, width, height, "scene");
        let (second_texture, second) = scene_target(device, format, width, height, "resolve");
        let bind_source = bind_view(device, &layout, &sampler, &params, &source, "source");
        let bind_second = bind_view(device, &layout, &sampler, &params, &second, "resolve");
        let chain = PostChain {
            aa_pipeline: pipeline("sf-render post-AA pipeline", "fs_aa"),
            sharpen_pipeline: pipeline("sf-render post-sharpen pipeline", "fs_sharpen"),
            layout,
            sampler,
            params,
            texture,
            source,
            second_texture,
            second,
            bind_source,
            bind_second,
            format,
            width,
            height,
        };
        chain.write(context, width, height);
        chain
    }

    /// Whether the passes were built for this format and size.
    pub fn matches(&self, format: wgpu::TextureFormat, width: u32, height: u32) -> bool {
        self.format == format && self.width == width && self.height == height
    }

    /// The image the frame draws its scene into.
    pub fn source(&self) -> &wgpu::TextureView {
        &self.source
    }

    /// The first image's texture (a capture may read it).
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    /// Follow a resize (and a format change): both images and the two bind groups are rebuilt.
    pub fn resize(
        &mut self,
        context: &GpuContext,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) {
        let (texture, source) = scene_target(&context.device, format, width, height, "scene");
        let (second_texture, second) =
            scene_target(&context.device, format, width, height, "resolve");
        self.bind_source = bind_view(
            &context.device,
            &self.layout,
            &self.sampler,
            &self.params,
            &source,
            "source",
        );
        self.bind_second = bind_view(
            &context.device,
            &self.layout,
            &self.sampler,
            &self.params,
            &second,
            "resolve",
        );
        self.texture = texture;
        self.source = source;
        self.second_texture = second_texture;
        self.second = second;
        self.format = format;
        self.width = width;
        self.height = height;
        self.write(context, width, height);
    }

    fn write(&self, context: &GpuContext, width: u32, height: u32) {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let params = [1.0 / w, 1.0 / h, crate::quality::sharpness().amount(), 0.0];
        context
            .queue
            .write_buffer(&self.params, 0, bytemuck::cast_slice(params.as_slice()));
    }

    /// Resolve the scene image into `target` (the swap-chain image, or the HDR linear one), in
    /// the order the settings ask for: anti-aliasing, then sharpening.
    pub fn run(&self, context: &GpuContext, target: &wgpu::TextureView) {
        let aa = crate::quality::post_aa().is_on();
        let sharp = crate::quality::sharpness().is_on();
        if !aa && !sharp {
            return;
        }
        self.write(context, self.width, self.height);
        let mut encoder = context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sf-render post-AA encoder"),
            });
        if aa && sharp {
            self.pass(
                &mut encoder,
                &self.aa_pipeline,
                &self.bind_source,
                &self.second,
                "sf-render post-AA pass",
            );
            self.pass(
                &mut encoder,
                &self.sharpen_pipeline,
                &self.bind_second,
                target,
                "sf-render post-sharpen pass",
            );
        } else if aa {
            self.pass(
                &mut encoder,
                &self.aa_pipeline,
                &self.bind_source,
                target,
                "sf-render post-AA pass",
            );
        } else {
            self.pass(
                &mut encoder,
                &self.sharpen_pipeline,
                &self.bind_source,
                target,
                "sf-render post-sharpen pass",
            );
        }
        context.queue.submit(Some(encoder.finish()));
    }

    fn pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        bind: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        label: &'static str,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// An image the chain draws through: one sample, the frame's own format, written and sampled.
fn scene_target(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    role: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let label = format!("sf-render post-AA {role}");
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn bind_view(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    params: &wgpu::Buffer,
    view: &wgpu::TextureView,
    role: &str,
) -> wgpu::BindGroup {
    let label = format!("sf-render post-AA bind group ({role})");
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(&label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: params.as_entire_binding(),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings' values and their spellings round-trip, both default to the original's look
    /// (which is what keeps every golden capture byte-identical), and the sharpen stays subtle.
    #[test]
    fn the_settings_round_trip_and_default_to_off() {
        assert_eq!(Preset::default(), Preset::Off);
        assert!(!Preset::default().is_on());
        assert!(Preset::Fxaa.is_on());
        for preset in [Preset::Off, Preset::Fxaa] {
            assert_eq!(Preset::from_setting(preset.setting()), preset);
            assert_eq!(Preset::parse(preset.name()), Some(preset));
        }
        assert_eq!(Preset::parse(" FXAA "), Some(Preset::Fxaa));
        assert_eq!(Preset::parse("smaa"), None);
        assert_eq!(Preset::from_setting(7), Preset::Off);
        assert_eq!(Sharpness::default(), Sharpness::Off);
        assert_eq!(Sharpness::default().amount(), 0.0);
        for level in [Sharpness::Off, Sharpness::Low, Sharpness::High] {
            assert_eq!(Sharpness::from_setting(level.setting()), level);
            assert_eq!(Sharpness::parse(level.name()), Some(level));
        }
        assert_eq!(Sharpness::from_setting(9), Sharpness::High);
        assert!(Sharpness::High.amount() < 0.75, "kept subtle");
    }

    /// A device to draw on, or none on a machine without one (the crate's other device tests).
    fn context() -> Option<GpuContext> {
        let _gpu = crate::capture::switches_lock();
        GpuContext::create().ok().flatten()
    }

    /// Write an image into a texture of the chain's own format.
    fn upload(
        context: &GpuContext,
        texture: &wgpu::Texture,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        pixels: &[[f32; 3]],
    ) {
        assert_eq!(
            format,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            "the test's format"
        );
        let mut bytes = Vec::new();
        for p in pixels {
            for c in p {
                bytes.push(crate::gpu::encode_srgb8(*c));
            }
            bytes.push(255);
        }
        context.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// A target the chain draws into, read back as linear light per pixel.
    fn target(context: &GpuContext, width: u32, height: u32) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = context.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("post-AA test target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    fn read(context: &GpuContext, texture: &wgpu::Texture, width: u32, height: u32) -> Vec<u8> {
        crate::gpu::read_texture_packed(&context.device, &context.queue, texture, width, height, 4)
            .unwrap_or_default()
    }

    /// A device run of the anti-aliasing pass: a 45-degree black/white edge; the columns it runs
    /// through land strictly between the two sides, and the flat columns are untouched.
    #[test]
    fn the_antialiasing_blends_the_edge_and_leaves_the_flat_pixels() {
        let Some(context) = context() else {
            return;
        };
        const W: u32 = 8;
        const H: u32 = 4;
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let chain = PostChain::new(&context, format, W, H);
        let level =
            |y: usize, x: usize| [0.0, 0.0, 0.0][0] + if x >= 3 + y.min(3) { 1.0 } else { 0.0 };
        let mut pixels = Vec::new();
        for y in 0..H as usize {
            for x in 0..W as usize {
                let v = level(y, x);
                pixels.push([v, v, v]);
            }
        }
        upload(&context, &chain.texture, format, W, H, &pixels);
        crate::quality::set_post_aa(Preset::Fxaa);
        crate::quality::set_sharpness(Sharpness::Off);
        let (image, view) = target(&context, W, H);
        chain.run(&context, &view);
        crate::quality::set_post_aa(Preset::Off);
        let raw = read(&context, &image, W, H);
        let at = |x: usize, y: usize| raw.get((y * W as usize + x) * 4).copied().unwrap_or(0);
        assert_eq!(at(0, 2), 0, "the flat black column is not mixed");
        assert_eq!(at(7, 1), 255, "the flat white column is not mixed");
        let mut blended = 0;
        for y in 0..H as usize {
            for x in 0..W as usize {
                let v = at(x, y);
                if v > 8 && v < 247 {
                    blended += 1;
                }
            }
        }
        assert!(
            blended >= 2,
            "the diagonal edge is resolved: {blended} blended pixels"
        );
    }

    /// A device run of the sharpen: a soft step becomes steeper, yet no pixel leaves the range
    /// its own neighbourhood held (the halo the crop at 4x proves absent).
    #[test]
    fn the_sharpen_steepens_a_soft_step_without_going_beyond_the_neighbours() {
        let Some(context) = context() else {
            return;
        };
        const W: u32 = 8;
        const H: u32 = 4;
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let chain = PostChain::new(&context, format, W, H);
        // A blurred vertical edge: 0.25, 0.5, 0.75 across three columns.
        let ramp = [0.15f32, 0.3, 0.45, 0.6, 0.75, 0.85, 0.92, 0.96];
        let mut pixels = Vec::new();
        for _ in 0..H as usize {
            for v in ramp {
                pixels.push([v, v, v]);
            }
        }
        upload(&context, &chain.texture, format, W, H, &pixels);
        crate::quality::set_post_aa(Preset::Off);
        crate::quality::set_sharpness(Sharpness::High);
        let (image, view) = target(&context, W, H);
        chain.run(&context, &view);
        crate::quality::set_sharpness(Sharpness::Off);
        let raw = read(&context, &image, W, H);
        let at =
            |x: usize, y: usize| f32::from(raw.get((y * W as usize + x) * 4).copied().unwrap_or(0));
        // The step's two middle columns move away from each other (a steeper edge) ...
        let (left, right) = (at(3, 2), at(4, 2));
        assert!(
            left < crate::gpu::encode_srgb8(0.6) as f32 + 0.5
                && right > crate::gpu::encode_srgb8(0.75) as f32 - 0.5,
            "the soft step steepens: {left} / {right}"
        );
        // ... and every pixel stays inside the range its four cross neighbours held, so no rim
        // (a halo) can appear along the edge.
        for y in 0..H as usize {
            for x in 0..W as usize {
                let v = at(x, y);
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for (dx, dy) in [(0i32, -1i32), (0, 1), (-1, 0), (1, 0)] {
                    let nx = (x as i32 + dx).clamp(0, W as i32 - 1) as usize;
                    let ny = (y as i32 + dy).clamp(0, H as i32 - 1) as usize;
                    let nv = at(nx, ny);
                    lo = lo.min(nv);
                    hi = hi.max(nv);
                }
                let own = crate::gpu::encode_srgb8(ramp.get(x).copied().unwrap_or(0.0)) as f32;
                assert!(
                    v >= lo.min(own) - 1.5 && v <= hi.max(own) + 1.5,
                    "({x},{y}) = {v} outside [{lo}, {hi}] around {own}"
                );
            }
        }
    }

    /// The pass's own cost per frame at 1080p and 4K: each draw is waited out, so the wall time
    /// is the GPU work plus the submit. Only with `OPENFORCE_POSTAA_TIMING` set (a measurement
    /// probe, not a check CI pays for): `cargo test -p sf-render --lib post_aa -- --nocapture`.
    #[test]
    fn timing_probe_of_the_passes_when_asked() {
        if std::env::var_os("OPENFORCE_POSTAA_TIMING").is_none() {
            return;
        }
        let Some(context) = context() else {
            return;
        };
        const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;
        for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
            let chain = PostChain::new(&context, FORMAT, w, h);
            // A scene-like image: a horizon of hard edges over a gradient, so the search is paid.
            let mut pixels = Vec::with_capacity((w * h) as usize);
            for y in 0..h {
                for x in 0..w {
                    let band = (x / 17 + y / 13) % 3;
                    let v = if (x + y) % 37 < 3 || band == 0 {
                        230
                    } else if band == 1 {
                        20
                    } else {
                        (x * 255 / w) as u8
                    };
                    pixels.push([v, v.saturating_add(9), v.saturating_sub(5)]);
                }
            }
            let mut bytes = Vec::with_capacity(pixels.len() * 4);
            for p in &pixels {
                bytes.extend_from_slice(p);
                bytes.push(255);
            }
            context.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &chain.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * w),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            let target = context.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("post-AA timing target"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let view = target.create_view(&wgpu::TextureViewDescriptor::default());
            // Warm the pipelines (a state's first draw compiles it) before timing it.
            for (aa, sharp) in [
                (Preset::Fxaa, Sharpness::Off),
                (Preset::Fxaa, Sharpness::High),
                (Preset::Off, Sharpness::High),
            ] {
                crate::quality::set_post_aa(aa);
                crate::quality::set_sharpness(sharp);
                for _ in 0..3 {
                    chain.run(&context, &view);
                }
                let _ = context.device.poll(wgpu::PollType::wait_indefinitely());
            }
            for (label, aa, sharp) in [
                ("off", Preset::Off, Sharpness::Off),
                ("fxaa", Preset::Fxaa, Sharpness::Off),
                ("fxaa+sharpen", Preset::Fxaa, Sharpness::High),
                ("sharpen", Preset::Off, Sharpness::High),
            ] {
                crate::quality::set_post_aa(aa);
                crate::quality::set_sharpness(sharp);
                // Three batches, the fastest reported: another lane on the same GPU can only
                // make a batch slower, never faster.
                let n = 20;
                let mut best = f64::INFINITY;
                for _ in 0..3 {
                    let began = std::time::Instant::now();
                    for _ in 0..n {
                        chain.run(&context, &view);
                    }
                    let _ = context.device.poll(wgpu::PollType::wait_indefinitely());
                    best = best.min(began.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
                }
                println!("post-AA timing {w}x{h} {label:12} {best:.3} ms per frame");
            }
            crate::quality::set_post_aa(Preset::Off);
            crate::quality::set_sharpness(Sharpness::Off);
        }
    }
}
