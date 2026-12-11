// SPDX-License-Identifier: GPL-3.0-or-later
//! Cautious bloom (lane visao31; `docs/PLAN.md` D19's item 2).
//!
//! The owner asked for bloom that only shows on light **well above white** — a spell, a fire, a
//! lamp, the sun's specular — with a high threshold and a soft knee, a low intensity, and a
//! small-to-medium radius: never the washed-out 2000s look, never a glow on the sky, the clouds,
//! the UI or a bright desert's sand.
//!
//! # What the picture does
//!
//! The chain runs in the **linear scene image** (the window draws into an `Rgba16Float` target when
//! this setting is on) and only while [`crate::quality::bloom`] is on:
//!
//! 1. a bright pass at half resolution, keeping each pixel's colour times how far its luminance is
//!    above [`THRESHOLD`] with [`KNEE`] of softness, so a pixel at white stays black and one well
//!    above it keeps a few percent;
//! 2. a separable 9-tap Gaussian blur of that image (horizontal, then vertical);
//! 3. the same image downsampled to a quarter and blurred again — the wider part of the radius;
//! 4. an additive composite of both at [`INTENSITY`] over the scene, before the present pass's tone
//!    mapping and before the UI (the HUD draws onto the surface afterwards, so it never blooms).
//!
//! The threshold is above white in the light the game ships: the Classic light caps an object's
//! light at 1.0, so its own diffuse can never bloom; what does reach past it is the self-illuminated
//! texel added on top of the lit colour (a fire mesh, a lamp's glass, a spell's emissive part) and
//! the specular term. With the Modern light the sun's own headroom can carry a bright white surface
//! past the threshold — a known difference, kept out of the shipped look by the default.

use std::num::NonZeroU64;
use std::sync::Mutex;

/// The luminance above which a pixel contributes. Above white, so nothing the Classic light can
/// light by its own diffuse reaches it (an object's light caps at 1.0): the self-illuminated texel
/// added on top of the lit colour is what does (a fire mesh, a lamp's glass, a spell's emissive
/// part), and the specular term. 1.2 keeps a bright sky's gradient (about 1.0) out of it.
pub const THRESHOLD: f32 = 1.20;
/// The softness of the threshold: `KNEE` of luminance is the band the weight ramps across, so a
/// highlight fades in instead of switching on at one luminance.
pub const KNEE: f32 = 0.30;
/// How much of the blurred light is added back, 0..1.
pub const INTENSITY: f32 = 0.14;

/// The chain's parameters, as the shader's `BloomParams`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BloomParams {
    /// x: the threshold, y: the knee, z: the intensity, w: unused.
    level: [f32; 4],
    /// x, y: the blur's step in UV (one source texel, on one axis); z, w unused.
    texel: [f32; 4],
}

const BLOOM_WGSL: &str = r#"
struct BloomParams {
    level: vec4<f32>,
    texel: vec4<f32>,
};
@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_src: sampler;
@group(0) @binding(2) var<uniform> bloom: BloomParams;
// The second source of the composite (the quarter image); a 1x1 stand-in elsewhere.
@group(0) @binding(3) var t_extra: texture_2d<f32>;

// The UV spans the *target* (0..1 over it), whatever the source's size: every pass here but the
// blurs reads a source of another size than it writes (RENDER-01-R34-reg34-1).
struct FullOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_full(@builtin(vertex_index) index: u32) -> FullOut {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let corner = corners[index];
    var out: FullOut;
    out.clip = vec4<f32>(corner, 0.0, 1.0);
    out.uv = vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5);
    return out;
}

// The bright pass: the pixel's colour, scaled by how far its luminance sits above the threshold.
// The reference soft-knee curve: the weight is 0 at the threshold, ramps quadratically across the
// knee and takes the excess above it, so the bloom starts from nothing instead of switching on.
@fragment
fn fs_bright(in: FullOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let c = textureSampleLevel(t_src, s_src, uv, 0.0).rgb;
    let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    let threshold = bloom.level.x;
    let knee = max(bloom.level.y, 1e-4);
    let soft = clamp(luma - threshold + knee, 0.0, 2.0 * knee);
    let curve = soft * soft / (4.0 * knee + 1e-5);
    let contribution = max(curve, luma - threshold) / max(luma, 1e-5);
    return vec4<f32>(max(c * contribution, vec3<f32>(0.0)), 1.0);
}

// A 9-tap Gaussian along one axis (the weights sum to 1: 0.227 + 2 * (0.1946 + 0.1216 + 0.0541 +
// 0.0162)).
@fragment
fn fs_blur(in: FullOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let step = bloom.texel.xy;
    var sum = textureSampleLevel(t_src, s_src, uv, 0.0).rgb * 0.227027;
    sum = sum + textureSampleLevel(t_src, s_src, uv + step, 0.0).rgb * 0.1945946;
    sum = sum + textureSampleLevel(t_src, s_src, uv - step, 0.0).rgb * 0.1945946;
    sum = sum + textureSampleLevel(t_src, s_src, uv + step * 2.0, 0.0).rgb * 0.1216216;
    sum = sum + textureSampleLevel(t_src, s_src, uv - step * 2.0, 0.0).rgb * 0.1216216;
    sum = sum + textureSampleLevel(t_src, s_src, uv + step * 3.0, 0.0).rgb * 0.054054;
    sum = sum + textureSampleLevel(t_src, s_src, uv - step * 3.0, 0.0).rgb * 0.054054;
    sum = sum + textureSampleLevel(t_src, s_src, uv + step * 4.0, 0.0).rgb * 0.016216;
    sum = sum + textureSampleLevel(t_src, s_src, uv - step * 4.0, 0.0).rgb * 0.016216;
    return vec4<f32>(max(sum, vec3<f32>(0.0)), 1.0);
}

// The quarter image: a 4-tap box average of the half image (one more stop of radius). `texel` here
// holds one half-size texel.
@fragment
fn fs_down(in: FullOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let step = bloom.texel.xy * 0.5;
    var sum = textureSampleLevel(t_src, s_src, uv + vec2<f32>(-step.x, -step.y), 0.0).rgb;
    sum = sum + textureSampleLevel(t_src, s_src, uv + vec2<f32>(step.x, -step.y), 0.0).rgb;
    sum = sum + textureSampleLevel(t_src, s_src, uv + vec2<f32>(-step.x, step.y), 0.0).rgb;
    sum = sum + textureSampleLevel(t_src, s_src, uv + vec2<f32>(step.x, step.y), 0.0).rgb;
    return vec4<f32>(sum * 0.25, 1.0);
}

// The composite: both blurs at the setting's intensity. It is added over the scene with an additive
// blend, so the scene is never read here.
@fragment
fn fs_combine(in: FullOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let half = textureSampleLevel(t_src, s_src, uv, 0.0).rgb;
    let quarter = textureSampleLevel(t_extra, s_src, uv, 0.0).rgb;
    return vec4<f32>((half + quarter * 0.9) * bloom.level.z, 1.0);
}
"#;

/// The chain's intermediate images for one frame size.
struct Targets {
    width: u32,
    height: u32,
    /// Half size: the bright pass, then the horizontal and vertical blurs in place.
    half: [wgpu::TextureView; 2],
    /// Quarter size: the wider part of the radius.
    quarter: [wgpu::TextureView; 2],
    /// One buffer per pass, each with its own step: bright (and the quarter's downsample), the
    /// half blur's x and y, the quarter blur's x and y.
    params: [wgpu::Buffer; 5],
}

impl Targets {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32) -> Targets {
        let make = |label: &str, w: u32, h: u32| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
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
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let half = ((width / 2).max(1), (height / 2).max(1));
        let quarter = ((width / 4).max(1), (height / 4).max(1));
        let (hx, hy) = (1.0 / half.0 as f32, 1.0 / half.1 as f32);
        let (qx, qy) = (1.0 / quarter.0 as f32, 1.0 / quarter.1 as f32);
        let steps = [
            [hx, hy, 0.0, 0.0],
            [hx, 0.0, 0.0, 0.0],
            [0.0, hy, 0.0, 0.0],
            [qx, 0.0, 0.0, 0.0],
            [0.0, qy, 0.0, 0.0],
        ];
        let params: [wgpu::Buffer; 5] = std::array::from_fn(|i| {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sf-render bloom params"),
                size: std::mem::size_of::<BloomParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let params = BloomParams {
                level: [THRESHOLD, KNEE, INTENSITY, 0.0],
                texel: steps.get(i).copied().unwrap_or([hx, hy, 0.0, 0.0]),
            };
            queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&params));
            buffer
        });
        Targets {
            width,
            height,
            half: [
                make("sf-render bloom half a", half.0, half.1),
                make("sf-render bloom half b", half.0, half.1),
            ],
            quarter: [
                make("sf-render bloom quarter a", quarter.0, quarter.1),
                make("sf-render bloom quarter b", quarter.0, quarter.1),
            ],
            params,
        }
    }
}

/// The cautious bloom chain: its pipelines and the frame size's scratch images.
pub struct BloomChain {
    layout: wgpu::BindGroupLayout,
    bright: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    combine: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    targets: Mutex<Option<Targets>>,
    /// A 1x1 `Rgba16Float` view for the source slot a pass does not read.
    none: wgpu::TextureView,
}

impl BloomChain {
    /// Build the chain's pipelines; the composite draws into the window's linear scene target.
    pub fn new(device: &wgpu::Device) -> BloomChain {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render bloom shader"),
            source: wgpu::ShaderSource::Wgsl(BLOOM_WGSL.into()),
        });
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("sf-render bloom layout"),
                entries: &[
                    texture_entry(0),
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
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<BloomParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    texture_entry(3),
                ],
            });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render bloom pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, blend: Option<wgpu::BlendState>, label: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_full"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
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
            label: Some("sf-render bloom sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let none = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("sf-render bloom none"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        BloomChain {
            layout,
            bright: pipeline("fs_bright", None, "sf-render bloom bright"),
            blur: pipeline("fs_blur", None, "sf-render bloom blur"),
            down: pipeline("fs_down", None, "sf-render bloom down"),
            combine: pipeline(
                "fs_combine",
                Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::REPLACE,
                }),
                "sf-render bloom combine",
            ),
            sampler,
            targets: Mutex::new(None),
            none,
        }
    }

    fn bind(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        extra: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render bloom bind"),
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
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(extra),
                },
            ],
        })
    }

    /// Encode the chain and add its result over `scene` (the frame's linear target). The caller
    /// runs this once per frame, after the scene's last pass and before the UI.
    pub fn encode(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        {
            let mut guard = match self.targets.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            let fresh = guard
                .as_ref()
                .is_none_or(|t| t.width != width || t.height != height);
            if fresh {
                *guard = Some(Targets::new(device, queue, width, height));
            }
        }
        let guard = match self.targets.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let Some(targets) = guard.as_ref() else {
            return;
        };
        // The lighting lab's threshold and intensity (the defaults are the constants above).
        let level = [
            crate::devtweak::lab(crate::devtweak::Lab::BloomThreshold),
            KNEE,
            crate::devtweak::lab(crate::devtweak::Lab::BloomStrength),
            0.0f32,
        ];
        for buffer in &targets.params {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(&level));
        }
        let mut pass = |pipeline: &wgpu::RenderPipeline,
                        bind: &wgpu::BindGroup,
                        view: &wgpu::TextureView,
                        label: &'static str,
                        load: wgpu::LoadOp<wgpu::Color>| {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rpass.set_pipeline(pipeline);
            rpass.set_bind_group(0, bind, &[]);
            rpass.draw(0..3, 0..1);
        };
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let bright = self.bind(device, scene, &self.none, &targets.params[0]);
        pass(
            &self.bright,
            &bright,
            &targets.half[0],
            "sf-render bloom bright pass",
            clear,
        );
        let blur_x = self.bind(device, &targets.half[0], &self.none, &targets.params[1]);
        pass(
            &self.blur,
            &blur_x,
            &targets.half[1],
            "sf-render bloom blur x",
            clear,
        );
        let blur_y = self.bind(device, &targets.half[1], &self.none, &targets.params[2]);
        pass(
            &self.blur,
            &blur_y,
            &targets.half[0],
            "sf-render bloom blur y",
            clear,
        );
        let down = self.bind(device, &targets.half[0], &self.none, &targets.params[0]);
        pass(
            &self.down,
            &down,
            &targets.quarter[0],
            "sf-render bloom down",
            clear,
        );
        let quarter_x = self.bind(device, &targets.quarter[0], &self.none, &targets.params[3]);
        pass(
            &self.blur,
            &quarter_x,
            &targets.quarter[1],
            "sf-render bloom quarter blur x",
            clear,
        );
        let quarter_y = self.bind(device, &targets.quarter[1], &self.none, &targets.params[4]);
        pass(
            &self.blur,
            &quarter_y,
            &targets.quarter[0],
            "sf-render bloom quarter blur y",
            clear,
        );
        let combine = self.bind(
            device,
            &targets.half[0],
            &targets.quarter[0],
            &targets.params[0],
        );
        // The composite adds over the scene: the scene must be *kept*, never cleared.
        pass(
            &self.combine,
            &combine,
            scene,
            "sf-render bloom combine",
            wgpu::LoadOp::Load,
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::gpu::GpuContext;

    const SIDE: u32 = 128;

    /// Run the chain over a black linear scene with one bright 8 x 8 block at `at`, and give the
    /// scene's red channel back (`None` without a device).
    fn bloomed(at: (u32, u32)) -> Option<Vec<f32>> {
        let context = {
            let _gpu = crate::capture::switches_lock();
            GpuContext::create().ok().flatten()?
        };
        let scene = context.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bloom test scene"),
            size: wgpu::Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // 8.0 as binary16 is 0x4800.
        let mut bytes = vec![0u8; (SIDE * SIDE * 8) as usize];
        for y in at.1..at.1 + 8 {
            for x in at.0..at.0 + 8 {
                let i = ((y * SIDE + x) * 8) as usize;
                for c in 0..3 {
                    bytes[i + 2 * c..i + 2 * c + 2].copy_from_slice(&0x4800u16.to_le_bytes());
                }
            }
        }
        context.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &scene,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIDE * 8),
                rows_per_image: Some(SIDE),
            },
            wgpu::Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
        );
        let view = scene.create_view(&wgpu::TextureViewDescriptor::default());
        let chain = BloomChain::new(&context.device);
        let mut encoder = context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        chain.encode(
            &context.device,
            &context.queue,
            &mut encoder,
            &view,
            SIDE,
            SIDE,
        );
        context.queue.submit([encoder.finish()]);
        let raw =
            crate::gpu::read_texture_packed(&context.device, &context.queue, &scene, SIDE, SIDE, 8)
                .unwrap();
        // Positive binary16 only (the scene holds no negative light).
        let half = |h: u16| -> f32 {
            let (e, m) = (i32::from(h >> 10), f32::from(h & 0x3ff));
            if e == 0 {
                m * 2f32.powi(-24)
            } else {
                (1.0 + m / 1024.0) * 2f32.powi(e - 15)
            }
        };
        Some(
            raw.as_chunks::<8>()
                .0
                .iter()
                .map(|px| half(u16::from_le_bytes([px[0], px[1]])))
                .collect(),
        )
    }

    /// RENDER-01-R34-reg34-1: a light blooms where it is and nowhere else. The passes read a
    /// source of another size than they write; taking the UV from the source's size drew a lamp
    /// again at twice its screen position (the owner's floating "ghost lights") and bloomed
    /// nothing outside the frame's top-left quarter.
    #[test]
    fn a_light_blooms_around_itself_at_every_place_of_the_frame() {
        for at in [(24u32, 24u32), (96, 96), (96, 24)] {
            let Some(red) = bloomed(at) else {
                return;
            };
            let here = |x: u32, y: u32| red[(y * SIDE + x) as usize];
            assert!(
                here(at.0 - 3, at.1 + 4) > 0.02,
                "{at:?}: no glow beside the light: {}",
                here(at.0 - 3, at.1 + 4)
            );
            // Far from the block (past the blurs' reach of about 20 pixels) nothing is added.
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let dx = (x as i32 - at.0 as i32 - 4).abs();
                    let dy = (y as i32 - at.1 as i32 - 4).abs();
                    if dx.max(dy) > 30 {
                        assert!(
                            here(x, y) < 0.002,
                            "{at:?}: a ghost at ({x}, {y}): {}",
                            here(x, y)
                        );
                    }
                }
            }
        }
    }
}
