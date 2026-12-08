// SPDX-License-Identifier: GPL-3.0-or-later
//! Screen-space ambient occlusion, contact scale (lane visao31; the owner's item in
//! `docs/PLAN.md` D19 / RENDER-01-29's SSAO row).
//!
//! # What it is for
//!
//! The owner asked for a *minimal* ambient occlusion: the small darkening where an object meets
//! the ground, in a building's inner corners and under its eaves. It must **not** read as a second
//! shadow: no wide, dark halo around figures and trees, no dark disc under a thing on open ground
//! (the owner's "blob shadow" warning, the reason the contact AO in the object shader was removed
//! in round 36, `RENDER-02-10`). The radius is therefore a thin **screen** rim ([`SCREEN_RADIUS`],
//! 8 px at 1080p) and the result only ever *reduces the frame's ambient term* — the sun's direct
//! light, the self-illuminated texels and the effect lights are untouched
//! (`shaders::OBJECT_WGSL`'s `ambient_occlusion`).
//!
//! # How it is built
//!
//! Two GPU steps, both only while [`crate::quality::ao`] is on:
//!
//! 1. **A depth prepass** of the solid scene (opaque submeshes without a hole in their texture, no
//!    swaying plants, no terrain) into a depth-only target at half the frame's size. A depth-only
//!    pipeline has no fragment stage, so the pass is cheap; the cut-outs are left out on purpose —
//!    a leaf card is a quad, and its whole quad in the depth would darken the ground under a tree
//!    in a disc, which is exactly the look the owner refused.
//! 2. **A half-resolution AO pass** that reconstructs world positions from that depth, estimates
//!    each pixel's normal from its neighbours, and integrates a dozen taps over the screen radius
//!    with a world-distance falloff (the classic obscurance test, see [`AO_WGSL`]).
//!
//! The result lives in an **R8Unorm** image the objects' fragment stage samples by screen position
//! and multiplies into `frame.ambient`. Its size is fixed ([`AO_WIDTH`] x [`AO_HEIGHT`]): the AO
//! signal is low-frequency, and a fixed image lets the material bind groups hold it for good, so a
//! window resize never rebuilds them (the reason it is not half of the window: the AO texture is
//! bound in every material's group, created once with the scene).
//!
//! # Why the objects and not the ground
//!
//! The ground already carries the engine's own contact map (`terrain.rs`, RENDER-01-29 §1) that
//! beds a building's footprint into the terrain. What it cannot do is darken the *receiver's* own
//! narrow places — the inside of a wall's corner, the underside of an eave, the crook of a
//! figure's arm — and that is what this pass adds. The terrain's shader is deliberately untouched,
//! so no AO can ever paint a disc on open ground.

use crate::gpu::{GpuContext, INSTANCE_BYTES};
use crate::scene::VERTEX_BYTES;
use std::num::NonZeroU64;
use std::sync::Mutex;

/// The fixed size of the AO image the objects sample. The AO is a smooth, contact-scale signal; at
/// 1920 x 1080 it is one texel per pixel on a 1080p window and a bilinear upsample on larger ones.
pub const AO_WIDTH: u32 = 1920;
/// See [`AO_WIDTH`].
pub const AO_HEIGHT: u32 = 1080;

/// The contact radius **on screen**: a share of the frame's height (0.0075 = 8 px at 1080p), so the
/// darkening reads as a thin contact rim at every camera distance. A fixed world radius would be a
/// handful of pixels at the RTS camera's 60-100 m and invisible in play; a fixed screen radius is
/// what the eye reads as "contact" at any zoom, and it cannot grow into a wide halo (it is 8 px,
/// not a disc around the object). The sample's own world reach follows the depth at that pixel.
pub const SCREEN_RADIUS: f32 = 0.0075;

/// How much of the ambient term the AO may take at a fully occluded pixel, 0..1: the brief's "low
/// intensity". A pixel that is fully inside a corner keeps `1 - STRENGTH` of its ambient light.
/// Raised from 0.6 to 0.8 (round 28 follow-up): at 0.6 the contact darkening existed in the
/// numbers but the owner's vision check read it as "barely visible" at the RTS camera. The
/// *terrain* is still never darkened, so a stronger value cannot draw a disc on open ground - it
/// only deepens an object's own rim.
pub const STRENGTH: f32 = 0.8;

/// The AO pass's parameters, as the shader's `AoParams`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct AoParams {
    /// The inverse of the camera's (rigid) view matrix.
    inv_view: [[f32; 4]; 4],
    /// The eye in world space (xyz): the normals are oriented towards it.
    eye: [f32; 4],
    /// x: near, y: far, z: `1 / tan(fov_y / 2)`, w: the aspect ratio.
    lens: [f32; 4],
    /// x, y: the depth target's size in pixels; z, w: the AO image's size in pixels.
    sizes: [f32; 4],
    /// x: the contact radius as a share of the frame's height, y: the strength, z: the normal
    /// bias, w: unused.
    shape: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DepthFrame {
    view_proj: [[f32; 4]; 4],
}

/// The depth-only shader: position through the scene's own instance model matrix. The vertex
/// stream is the renderer's (`scene::Vertex` + `INSTANCE_BYTES`), so the same buffers draw.
const DEPTH_WGSL: &str = r#"
// Only the first member of the frame uniform is read (the buffer holds the whole frame; a shader
// may declare less than a binding offers).
struct Frame {
    view_proj: mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> frame: Frame;

struct Instance {
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
};

@vertex
fn vs_depth(@location(0) position: vec3<f32>, inst: Instance) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(inst.m0, inst.m1, inst.m2, inst.m3);
    return frame.view_proj * model * vec4<f32>(position, 1.0);
}
"#;

/// The AO shader. Reconstructs the world position of a depth texel (the camera's projection is the
/// left-handed `[0, 1]` one of `math::Mat4::perspective_lh`), takes the receiver's normal from the
/// nearer of its two neighbours on each axis, and tests a hemisphere of taps:
///
/// * a tap behind the receiver's surface (below its horizon) contributes nothing: the test is
///   `dot(n, dir)`, so a flat wall's own plane never occludes itself;
/// * a tap further than the radius contributes nothing (a squared falloff on the world distance):
///   this is what keeps a distant hill or a figure's background from darkening it, and it is why
///   the pass cannot paint a wide halo;
/// * a per-pixel rotation of the tap pattern (interleaved gradient noise) hides the dozen taps in
///   the bilinear filtering the objects do.
const AO_WGSL: &str = r#"
struct AoParams {
    inv_view: mat4x4<f32>,
    eye: vec4<f32>,
    lens: vec4<f32>,
    sizes: vec4<f32>,
    shape: vec4<f32>,
};
@group(0) @binding(0) var t_depth: texture_depth_2d;
@group(0) @binding(1) var<uniform> ao: AoParams;

fn load_depth(pixel: vec2<i32>) -> f32 {
    let size = vec2<i32>(ao.sizes.xy);
    let p = clamp(pixel, vec2<i32>(0), size - vec2<i32>(1));
    return textureLoad(t_depth, p, 0);
}

// The view-space distance (along the camera's forward axis) of a depth value.
fn view_distance(d: f32) -> f32 {
    let near = ao.lens.x;
    let far = ao.lens.y;
    return near * far / max(far - d * (far - near), 1e-6);
}

// A normalized screen position (0..1) to the world point the depth there holds.
fn world_at(uv: vec2<f32>) -> vec3<f32> {
    let size = vec2<f32>(ao.sizes.xy);
    let d = load_depth(vec2<i32>(uv * size));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let z = view_distance(d);
    let f = ao.lens.z;
    let aspect = ao.lens.w;
    let view = vec3<f32>(ndc.x * z * aspect / max(f, 1e-6), ndc.y * z / max(f, 1e-6), z);
    let world = ao.inv_view * vec4<f32>(view, 1.0);
    return world.xyz;
}

@vertex
fn vs_full(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(corners[index], 0.0, 1.0);
}

@fragment
fn fs_ao(@builtin(position) clip: vec4<f32>) -> @location(0) vec4<f32> {
    let ao_size = ao.sizes.zw;
    let uv = clip.xy / ao_size;
    let p = world_at(uv);
    let step_uv = 1.0 / ao.sizes.xy;
    // The receiver's normal, from the nearer neighbour on each axis (a silhouette's background is
    // never a normal).
    let pr = world_at(uv + vec2<f32>(step_uv.x, 0.0));
    let pl = world_at(uv - vec2<f32>(step_uv.x, 0.0));
    let pu = world_at(uv - vec2<f32>(0.0, step_uv.y));
    let pd = world_at(uv + vec2<f32>(0.0, step_uv.y));
    let dx = select(pr - p, p - pl, length(p - pr) > length(p - pl));
    let dy = select(pu - p, p - pd, length(p - pu) > length(p - pd));
    var n = cross(dx, dy);
    let len = length(n);
    if (len < 1e-9) {
        return vec4<f32>(1.0);
    }
    n = n / len;
    // The cross product's sign follows the winding; the surface faces the eye.
    if (dot(n, ao.eye.xyz - p) < 0.0) {
        n = -n;
    }
    let distance = view_distance(load_depth(vec2<i32>(clip.xy * ao.sizes.xy / ao_size)));
    // The pattern's rotation, per AO pixel (interleaved gradient noise, Jimenez 2014).
    let noise = fract(52.9829189 * fract(dot(clip.xy, vec2<f32>(0.06711056, 0.00583715))));
    // The contact radius on screen (`shape.x` of the frame's height) and, for this pixel's depth,
    // the world distance that radius covers: the falloff's reach, so a sample from a surface the
    // rim does not reach contributes nothing.
    let radius_px = ao.shape.x * ao.sizes.w;
    let radius = radius_px * 2.0 * distance / max(ao.lens.z * ao.sizes.w, 1e-4);
    var occ = 0.0;
    for (var i = 0u; i < 12u; i++) {
        let t = (f32(i) + 0.5) / 12.0;
        let angle = noise * 6.2831853 + f32(i) * 2.3999632;
        let offset = vec2<f32>(cos(angle), sin(angle)) * (t * radius_px) / ao_size;
        let q = world_at(uv + offset);
        let v = q - p;
        let d2 = dot(v, v);
        let falloff = clamp(1.0 - d2 / (radius * radius), 0.0, 1.0);
        if (falloff <= 0.0) {
            continue;
        }
        let dir = v * inverseSqrt(max(d2, 1e-8));
        occ += max(0.0, dot(n, dir) - ao.shape.z) * falloff * falloff;
    }
    // The taps are spread over the disc's rings, so a full hemisphere gives about a third of the
    // count; the strength scales the remainder into 0..1.
    let openness = clamp(1.0 - occ * ao.shape.y / 6.0, 0.0, 1.0);
    return vec4<f32>(openness);
}
"#;

/// The depth prepass's target at the frame's half size (rebuilt when the frame resizes).
struct Scratch {
    width: u32,
    height: u32,
    view: wgpu::TextureView,
}

/// The AO pass: the fixed result image, the depth prepass pipeline and the resolve pipeline.
pub struct AoPass {
    /// The image the objects' fragment stage samples (fixed size, see [`AO_WIDTH`]).
    view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    depth_pipeline: wgpu::RenderPipeline,
    compute_pipeline: wgpu::RenderPipeline,
    compute_bgl: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    scratch: Mutex<Option<Scratch>>,
}

impl AoPass {
    /// Build the pass for a device: the fixed result image, the two pipelines and their parameter
    /// buffer. `frame_bgl` is the renderer's frame layout (group 0), which both shaders read.
    pub fn new(context: &GpuContext, frame_bgl: &wgpu::BindGroupLayout) -> AoPass {
        let device = &context.device;
        let depth_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render ao depth shader"),
            source: wgpu::ShaderSource::Wgsl(DEPTH_WGSL.into()),
        });
        let ao_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render ao shader"),
            source: wgpu::ShaderSource::Wgsl(AO_WGSL.into()),
        });
        let depth_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render ao depth layout"),
            bind_group_layouts: &[Some(frame_bgl)],
            immediate_size: 0,
        });
        let vertices = [wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 0,
        }];
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: VERTEX_BYTES as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &vertices,
        };
        // The instance model matrix: the renderer's stream, its first four vec4s.
        let instance_attributes: [wgpu::VertexAttribute; 4] =
            std::array::from_fn(|i| wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16 * i as u64,
                shader_location: 3 + i as u32,
            });
        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: INSTANCE_BYTES,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &instance_attributes,
        };
        let depth_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render ao depth prepass"),
            layout: Some(&depth_layout),
            vertex: wgpu::VertexState {
                module: &depth_shader,
                entry_point: Some("vs_depth"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(vertex_layout), Some(instance_layout)],
            },
            // No fragment stage at all: only the depth is wanted, and the AO pass reads it.
            fragment: None,
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                // The prepass keeps both sides: a wall's inner face is what a corner's shading
                // comes from, and the object pipelines' cull state is per material.
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let compute_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render ao layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(std::mem::size_of::<AoParams>() as u64),
                    },
                    count: None,
                },
            ],
        });
        let compute_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render ao compute layout"),
            bind_group_layouts: &[Some(&compute_bgl)],
            immediate_size: 0,
        });
        let compute_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render ao compute"),
            layout: Some(&compute_layout),
            vertex: wgpu::VertexState {
                module: &ao_shader,
                entry_point: Some("vs_full"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &ao_shader,
                entry_point: Some("fs_ao"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R8Unorm,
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
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render ao result"),
            size: wgpu::Extent3d {
                width: AO_WIDTH,
                height: AO_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render ao sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render ao params"),
            size: std::mem::size_of::<AoParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        AoPass {
            view,
            sampler,
            depth_pipeline,
            compute_pipeline,
            compute_bgl,
            params,
            scratch: Mutex::new(None),
        }
    }

    /// The image the objects' fragment stage samples, and its sampler.
    pub fn result(&self) -> (&wgpu::TextureView, &wgpu::Sampler) {
        (&self.view, &self.sampler)
    }

    /// The depth-only pipeline of the prepass.
    pub fn depth_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.depth_pipeline
    }

    /// The half-size depth target for this frame's size, created on the first call and on a resize.
    pub fn depth_target(
        &self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Option<wgpu::TextureView> {
        let (w, h) = ((width / 2).max(1), (height / 2).max(1));
        let mut guard = self.scratch.lock().ok()?;
        let fresh = guard.as_ref().is_none_or(|s| s.width != w || s.height != h);
        if fresh {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("sf-render ao depth"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            *guard = Some(Scratch {
                width: w,
                height: h,
                view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            });
        }
        guard.as_ref().map(|s| s.view.clone())
    }

    /// The AO pass itself: read `depth`, write the result image. `lens` is `(near, far,
    /// 1 / tan(fov_y / 2), aspect)` of the camera the prepass drew with, `view` its view matrix.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        lens: (f32, f32, f32, f32),
        camera: &crate::camera::Camera,
        depth_size: (u32, u32),
    ) {
        let eye = camera.eye;
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::bytes_of(&AoParams {
                inv_view: camera.view().inverse_rigid().to_arrays(),
                eye: [eye.x, eye.y, eye.z, 1.0],
                lens: [lens.0, lens.1, lens.2, lens.3],
                sizes: [
                    depth_size.0 as f32,
                    depth_size.1 as f32,
                    AO_WIDTH as f32,
                    AO_HEIGHT as f32,
                ],
                shape: [SCREEN_RADIUS, STRENGTH, 0.02, 0.0],
            }),
        );
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render ao bind"),
            layout: &self.compute_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.params.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sf-render ao compute"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.compute_pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
}
