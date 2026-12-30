// SPDX-License-Identifier: GPL-3.0-or-later
//! Lighting Extreme's **wide bloom** (ours, lane xgi38, owner 2026-12-09;
//! `docs/spec/RENDER-01.md` RENDER-01-R38-xgi38-4). Replaces the cautious bloom (lane visao31)
//! while Lighting Extreme's HDR chain ([`crate::xtune::K::Hdr`]) draws; nothing below Extreme
//! runs it.
//!
//! The method is the usual mip chain (as in J. Jimenez, *Next Generation Post Processing in
//! Call of Duty: Advanced Warfare*, SIGGRAPH 2014): the linear picture is taken down in
//! [`LEVELS`] halvings with a 13-tap filter (the first with a luminance-weighted average, so a
//! single hot pixel does not flicker), each level is brought back up with a 3 x 3 tent and added
//! to the one above it at [`crate::xtune::K::BloomRadius`], and the top is added over the picture
//! at [`crate::xtune::K::BloomStrength`]. The weights of every filter sum to one and the sum of
//! the levels is divided by their own weights, so the bloom adds that share of the light above
//! the threshold and never more: a lamp's light spreads, it is not made. The threshold is read
//! after the eye's exposure ([`crate::xscreen`]), with a soft knee, so a dim night has no haze.

use std::sync::Mutex;

/// The halvings of the chain below the half-size first level.
pub const LEVELS: usize = 6;
/// The knee of the threshold, in luminance after the exposure (ours).
pub const KNEE: f32 = 0.35;

const WGSL: &str = r#"
struct Params {
    // threshold, knee, strength, radius
    level: vec4<f32>,
    // the sum of the levels' weights (the up chain's normalisation), unused x3
    norm: vec4<f32>,
};
@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_lin: sampler;
@group(0) @binding(2) var<uniform> params: Params;
// (exposure, log-average luminance, unused, unused) of `crate::xscreen`.
@group(0) @binding(3) var<storage, read> eye: vec4<f32>;

struct FullOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_full(@builtin(vertex_index) index: u32) -> FullOut {
    var corners = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    let corner = corners[index];
    var out: FullOut;
    out.clip = vec4<f32>(corner, 0.0, 1.0);
    out.uv = vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5);
    return out;
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn tap(uv: vec2<f32>) -> vec3<f32> {
    let c = textureSampleLevel(t_src, s_lin, uv, 0.0).rgb;
    // A NaN or Inf texel (a zero-length normal in the lit pass, a zero divisor) would spread
    // through every weight of the filter below and blacken its whole footprint: it is dropped,
    // and the rest clamped, before any arithmetic (MOD-02-56). WGSL has no `isNan`: a NaN is
    // the only value not equal to itself, and an Inf exceeds every HDR range.
    let ok = all(c == c) && all(abs(c) < vec3<f32>(3.0e38));
    return select(vec3<f32>(0.0), clamp(c, vec3<f32>(0.0), vec3<f32>(1e30)), ok);
}

// The 13-tap filter: five overlapping 2 x 2 boxes (centre 0.5, corners 0.125 each).
struct Boxes {
    centre: vec3<f32>,
    a: vec3<f32>,
    b: vec3<f32>,
    c: vec3<f32>,
    d: vec3<f32>,
};

fn boxes(uv: vec2<f32>) -> Boxes {
    let t = 1.0 / vec2<f32>(textureDimensions(t_src));
    let A = tap(uv + t * vec2<f32>(-2.0, -2.0));
    let B = tap(uv + t * vec2<f32>(0.0, -2.0));
    let C = tap(uv + t * vec2<f32>(2.0, -2.0));
    let D = tap(uv + t * vec2<f32>(-1.0, -1.0));
    let E = tap(uv + t * vec2<f32>(1.0, -1.0));
    let F = tap(uv + t * vec2<f32>(-2.0, 0.0));
    let G = tap(uv);
    let H = tap(uv + t * vec2<f32>(2.0, 0.0));
    let I = tap(uv + t * vec2<f32>(-1.0, 1.0));
    let J = tap(uv + t * vec2<f32>(1.0, 1.0));
    let K = tap(uv + t * vec2<f32>(-2.0, 2.0));
    let L = tap(uv + t * vec2<f32>(0.0, 2.0));
    let M = tap(uv + t * vec2<f32>(2.0, 2.0));
    var o: Boxes;
    o.centre = (D + E + I + J) * 0.25;
    o.a = (A + B + F + G) * 0.25;
    o.b = (B + C + G + H) * 0.25;
    o.c = (F + G + K + L) * 0.25;
    o.d = (G + H + L + M) * 0.25;
    return o;
}

// The first level: the boxes weighted by 1 / (1 + luminance) (a hot pixel counts as one), then
// the soft threshold after the exposure.
@fragment
fn fs_first(in: FullOut) -> @location(0) vec4<f32> {
    let o = boxes(in.uv);
    let wc = 0.5 / (1.0 + luma(o.centre));
    let wa = 0.125 / (1.0 + luma(o.a));
    let wb = 0.125 / (1.0 + luma(o.b));
    let wcc = 0.125 / (1.0 + luma(o.c));
    let wd = 0.125 / (1.0 + luma(o.d));
    let c = (o.centre * wc + o.a * wa + o.b * wb + o.c * wcc + o.d * wd) / (wc + wa + wb + wcc + wd);
    var exposure = eye.x;
    if (exposure <= 0.0) {
        exposure = 1.0;
    }
    let l = luma(c) * exposure;
    let knee = max(params.level.y, 1e-4);
    let soft = clamp(l - params.level.x + knee, 0.0, 2.0 * knee);
    let curve = soft * soft / (4.0 * knee);
    let keep = max(curve, l - params.level.x) / max(l, 1e-5);
    return vec4<f32>(c * max(keep, 0.0), 1.0);
}

@fragment
fn fs_down(in: FullOut) -> @location(0) vec4<f32> {
    let o = boxes(in.uv);
    return vec4<f32>(o.centre * 0.5 + (o.a + o.b + o.c + o.d) * 0.125, 1.0);
}

// The 3 x 3 tent of the smaller level, times the radius (added onto the larger level).
fn tent(uv: vec2<f32>) -> vec3<f32> {
    let t = 1.0 / vec2<f32>(textureDimensions(t_src));
    var s = tap(uv) * 4.0;
    s = s + (tap(uv + vec2<f32>(t.x, 0.0)) + tap(uv - vec2<f32>(t.x, 0.0)) + tap(uv + vec2<f32>(0.0, t.y)) + tap(uv - vec2<f32>(0.0, t.y))) * 2.0;
    s = s + tap(uv + t) + tap(uv - t) + tap(uv + vec2<f32>(t.x, -t.y)) + tap(uv + vec2<f32>(-t.x, t.y));
    return s / 16.0;
}

@fragment
fn fs_up(in: FullOut) -> @location(0) vec4<f32> {
    return vec4<f32>(tent(in.uv) * params.level.w, 1.0);
}

// Onto the picture: the top level over the levels' weights, at the strength.
@fragment
fn fs_add(in: FullOut) -> @location(0) vec4<f32> {
    return vec4<f32>(tent(in.uv) * (params.level.z / max(params.norm.x, 1.0)), 0.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    level: [f32; 4],
    norm: [f32; 4],
}

/// The sum of the levels' weights for a radius `r`: `1 + r + r^2 + ...` over the chain.
pub fn norm(radius: f32) -> f32 {
    (0..=LEVELS).map(|i| radius.powi(i as i32)).sum()
}

/// One level of the chain.
struct Level {
    view: wgpu::TextureView,
    /// Reading this level (the next down pass, or the up pass into the one above).
    group: wgpu::BindGroup,
}

struct Chain {
    size: (u32, u32),
    levels: Vec<Level>,
}

/// The chain's GPU resources; the levels follow the picture's size.
pub struct Bloom {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    first: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
    add: wgpu::RenderPipeline,
    chain: Mutex<Option<Chain>>,
}

impl Bloom {
    pub fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render xbloom"),
            source: wgpu::ShaderSource::Wgsl(WGSL.into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render xbloom layout"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                entry(
                    2,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(
                    3,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render xbloom pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let pipeline = |fragment: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("sf-render xbloom pass"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_full"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba16Float,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render xbloom sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render xbloom params"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            first: pipeline("fs_first", None),
            down: pipeline("fs_down", None),
            up: pipeline("fs_up", Some(additive)),
            add: pipeline("fs_add", Some(additive)),
            layout,
            sampler,
            params,
            chain: Mutex::new(None),
        }
    }

    fn group(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        eye: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render xbloom group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: eye.as_entire_binding(),
                },
            ],
        })
    }

    fn pass(
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        group: &wgpu::BindGroup,
        view: &wgpu::TextureView,
        clear: bool,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sf-render xbloom pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: if clear {
                        wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Bloom the linear `target` (`width` x `height`) in place. `eye` is the exposure's
    /// storage buffer (`crate::xscreen::Screen::eye_buffer`).
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        eye: &wgpu::Buffer,
    ) {
        use crate::devtweak::{lab, Lab};
        use crate::xtune::{get, K};
        // The lighting lab's bloom rows (lane xlab36) scale this chain's own as factors: at
        // their defaults (the cautious bloom's constants) they leave it as it is.
        let strength = get(K::BloomStrength) * lab(Lab::BloomStrength) / crate::bloom::INTENSITY;
        let threshold = get(K::BloomThreshold) * lab(Lab::BloomThreshold) / crate::bloom::THRESHOLD;
        if strength <= 0.0 || width < 4 || height < 4 {
            return;
        }
        let radius = get(K::BloomRadius);
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::bytes_of(&Params {
                level: [threshold, KNEE, strength, radius],
                norm: [norm(radius), 0.0, 0.0, 0.0],
            }),
        );
        let mut held = self
            .chain
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if held.as_ref().map(|c| c.size) != Some((width, height)) {
            let mut levels = Vec::new();
            let (mut w, mut h) = (width.div_ceil(2), height.div_ceil(2));
            for _ in 0..=LEVELS {
                let view = device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("sf-render xbloom level"),
                        size: wgpu::Extent3d {
                            width: w.max(1),
                            height: h.max(1),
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
                    .create_view(&wgpu::TextureViewDescriptor::default());
                let group = self.group(device, &view, eye);
                levels.push(Level { view, group });
                w = w.div_ceil(2);
                h = h.div_ceil(2);
            }
            *held = Some(Chain {
                size: (width, height),
                levels,
            });
        }
        let Some(chain) = held.as_ref() else {
            return;
        };
        let Some(top) = chain.levels.first() else {
            return;
        };
        let from_target = self.group(device, target, eye);
        Self::pass(encoder, &self.first, &from_target, &top.view, true);
        for pair in chain.levels.windows(2) {
            if let [above, below] = pair {
                Self::pass(encoder, &self.down, &above.group, &below.view, true);
            }
        }
        for pair in chain.levels.windows(2).rev() {
            if let [above, below] = pair {
                Self::pass(encoder, &self.up, &below.group, &above.view, false);
            }
        }
        Self::pass(encoder, &self.add, &top.group, target, false);
    }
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

    /// The chain's normalisation is the sum of its levels' weights: a radius of 1 weighs every
    /// level alike, a small one leaves the top alone.
    #[test]
    fn the_levels_weights_sum_to_the_normalisation() {
        assert!((norm(1.0) - (LEVELS + 1) as f32).abs() < 1e-6);
        assert!((norm(0.0) - 1.0).abs() < 1e-6);
        let r: f32 = 0.8;
        let sum: f32 = (0..=LEVELS).map(|i| r.powi(i as i32)).sum();
        assert!((norm(r) - sum).abs() < 1e-5);
    }

    /// The source names every pass the chain draws, and it parses and validates.
    #[test]
    fn the_shader_has_every_pass_and_validates() {
        for f in ["fs_first", "fs_down", "fs_up", "fs_add", "vs_full"] {
            assert!(WGSL.contains(&format!("fn {f}(")), "{f}");
        }
        let module = naga::front::wgsl::parse_str(WGSL).expect("parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("validates");
    }
}
