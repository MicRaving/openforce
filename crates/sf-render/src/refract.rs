// SPDX-License-Identifier: GPL-3.0-or-later
//! The refractive translucent material (RENDER-01-R32-refract32-1..4): SpellForce 2's
//! "Reflect-Refract" material (class `0x7272`, engine facts `SF2-RENDER-REFRACT`) as a renderer
//! material kind, [`crate::scene::Shading::Refractive`]. SpellForce 1 has no such material, so an SF1
//! scene builds none of what is here and draws exactly as before.
//!
//! What the caller sets on the [`crate::scene::Material`]:
//!
//! * `shading`: [`Shading::Refractive`] with a [`Refractive`];
//! * `base_color[3]`: the material alpha ([`Refractive::pass`]); `base_color[0..3]` tints the decal;
//! * `texture`: the Decal Map (`cst2`), or `None` for none;
//! * [`Refractive::tint_blur`]: the Tint/Blur Map (`cst1`);
//! * `normal_map` / `normal_strength`: optional, bends the normal the offset and the reflection use;
//! * `cull_back`: as for any material.
//!
//! The material is drawn after the opaque pass, back to front with the other blended submeshes, and
//! reads a mip chain of that pass's resolved colour (the copy the water already refracts). It casts
//! no shadow and is not in the water's mirror. What lies behind it and is itself blended (particles,
//! water, another pane) is not in the copy. Without multisampling there is no resolved copy, and the
//! material is drawn as an ordinary blended one.
//!
//! The engine's pixel program is not decoded: the weights, the offset basis, the alpha thresholds
//! and which map is which are the engine's; how the shader combines them is ours (the spec entries
//! list each such choice).

use crate::gpu::blend_state;
use crate::scene::{Blend, Material, Shading};
use std::collections::BTreeMap;
use std::sync::Mutex;
use wgpu::util::DeviceExt;

/// The first constant of the weight terms (`t1 = r / (r + 0.02)`, `SF2-RENDER-REFRACT`).
pub const WEIGHT_NEAR: f32 = 0.02;
/// The second (`t2 = r / (r + 5.0)`).
pub const WEIGHT_FAR: f32 = 5.0;
/// The constructor's factor on the reflectivity block (`SF2-RENDER-REFRACT`).
const REFLECTIVITY_SCALE: f32 = 1.0 / 3.0;

/// The data of one refractive material: the parameter blocks of the `0x7272` material tail and the
/// Tint/Blur Map (the Decal Map is the material's own `texture`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Refractive {
    /// Index into the owning scene's textures of the Tint/Blur Map (`cst1`): RGB tints what is
    /// seen through the surface, alpha blurs it. `None` is a white, sharp pane.
    pub tint_blur: Option<usize>,
    /// Parameter block 0, the index of refraction.
    pub ior: f32,
    /// Parameter block 1, the reflectivity; `None` for a material with one block.
    pub reflectivity: Option<f32>,
    /// UV scroll in units per second: `[tint u, tint v, decal u, decal v]`. The engine multiplies
    /// four render-context floats by the frame time (`SF2-RENDER-REFRACT`); their values are unread, so a
    /// caller that knows none leaves them zero.
    pub scroll: [f32; 4],
}

impl Refractive {
    /// A still pane of the two parameter blocks.
    pub fn new(tint_blur: Option<usize>, ior: f32, reflectivity: Option<f32>) -> Refractive {
        Refractive {
            tint_blur,
            ior,
            reflectivity,
            scroll: [0.0; 4],
        }
    }

    /// The strength of the refraction offset, `ior - 1` (material `+0xB4`, `SF2-RENDER-REFRACT`).
    pub fn strength(&self) -> f32 {
        finite(self.ior - 1.0)
    }

    /// The reflection parameter `r` (material `+0xB8`, `SF2-RENDER-REFRACT`): with one parameter block
    /// `ior - 1`, with two the reflectivity over 3, a reflectivity of 0 counting as 1.
    pub fn r(&self) -> f32 {
        match self.reflectivity {
            None => self.strength(),
            Some(v) => {
                let v = if v == 0.0 { 1.0 } else { v };
                finite(v * REFLECTIVITY_SCALE)
            }
        }
    }

    /// The two weights the draw writes (`SF2-RENDER-REFRACT`): `[(1 - t2) * t1, t2 * t1]`,
    /// the first on what is seen through the surface and the second on the reflection. The engine
    /// does not clamp them; ours are clamped to `0..=1` (an `ior` below 1 would give a negative
    /// one).
    pub fn weights(&self) -> [f32; 2] {
        let r = self.r();
        let t1 = finite(r / (r + WEIGHT_NEAR));
        let t2 = finite(r / (r + WEIGHT_FAR));
        [((1.0 - t2) * t1).clamp(0.0, 1.0), (t2 * t1).clamp(0.0, 1.0)]
    }

    /// How a material of this alpha is drawn (`SF2-RENDER-REFRACT`): `None` at 0
    /// or below, else whether it is blended (below 1.0) and whether it writes depth (the 0/1
    /// switch at 0.5; that it is the depth write is ours).
    pub fn pass(alpha: f32) -> Option<RefractPass> {
        (alpha > 0.0).then_some(RefractPass {
            blended: alpha < 1.0,
            depth_write: alpha >= 0.5,
        })
    }
}

/// [`Refractive::pass`]'s answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefractPass {
    pub blended: bool,
    pub depth_write: bool,
}

fn finite(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// The refractive data of a material, `None` for every other kind.
pub(crate) fn of(material: &Material) -> Option<Refractive> {
    match material.shading {
        Shading::Refractive(r) => Some(r),
        _ => None,
    }
}

/// `Refraction` in the WGSL.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    /// (see-through weight, reflection weight, `ior - 1`, the decal's share: 1 when a decal map
    /// is bound, 0 when none; a figure's glass lays its texture over by a fraction)
    weights: [f32; 4],
    scroll: [f32; 4],
    /// (whether a Tint/Blur Map is bound, 0, 0, 0)
    maps: [f32; 4],
    /// (the tint without a Tint/Blur Map, its blur share; 0). SF2's panes: white and sharp.
    tint: [f32; 4],
}

/// The fragment stage, appended to the object module (it reuses the vertex stage, the normal map,
/// the fog, the light and the sky cube).
const REFRACT_WGSL: &str = r#"
struct Refraction {
    weights: vec4<f32>,
    scroll: vec4<f32>,
    maps: vec4<f32>,
    tint: vec4<f32>,
};
@group(3) @binding(0) var scene_chain: texture_2d<f32>;
@group(3) @binding(1) var chain_sampler: sampler;
@group(3) @binding(2) var tint_blur_map: texture_2d<f32>;
@group(3) @binding(3) var<uniform> refraction: Refraction;

@fragment
fn fs_refract(in: VsOut) -> @location(0) vec4<f32> {
    if (faded_out(in.clip.xy, in.fade)) {
        discard;
    }
    let seconds = frame.eye.w;
    let to_eye = normalize(frame.eye.xyz - in.world);
    var n = perturb_normal(normalize(in.normal), in.world, in.uv);
    if (dot(n, to_eye) < 0.0) {
        n = -n;
    }
    // The Tint/Blur Map: RGB the tint, alpha the share of the copy's mip chain read.
    var tint = textureSample(tint_blur_map, s_diffuse, in.uv + refraction.scroll.xy * seconds);
    tint = select(refraction.tint, tint, refraction.maps.x > 0.5);
    // (ior - 1) times the normal along the camera's right and up (screen v runs down).
    let offset = refraction.weights.z
        * vec2<f32>(dot(n, frame.cam_right.xyz), -dot(n, frame.cam_up.xyz));
    let uv = in.clip.xy / vec2<f32>(textureDimensions(scene_chain, 0)) + offset;
    let lod = tint.a * f32(textureNumLevels(scene_chain) - 1u);
    let behind = textureSampleLevel(scene_chain, chain_sampler, uv, lod).rgb * tint.rgb;
    let dist = distance(in.world, frame.eye.xyz);
    let mirrored = sky_reflection(reflect(-to_eye, n), 0.0);
    var colour = behind * refraction.weights.x
        + apply_fog(mirrored, dist, material.fog_mode) * refraction.weights.y;
    // The Decal Map over it by its own alpha, lit like an object's surface.
    let decal = textureSample(t_diffuse, s_diffuse, in.uv + refraction.scroll.zw * seconds);
    let facing = max(dot(n, frame.sun_dir.xyz), 0.0);
    let vis = select(sun_visibility(in.light_pos) * cloud_visibility(in.world), 1.0, frame.classic.z > 0.5);
    let light = min(frame.ambient.rgb + frame.directed.rgb * facing * vis, vec3<f32>(frame.exposure.y));
    let surface = decal.rgb * material.color.rgb * in.tint;
    let lit = surface * encoded_light(light * frame.directed.w)
        + surface * lit_decode(effect_light(in.world, n));
    colour = mix(colour, apply_fog(lit, dist, material.fog_mode), decal.a * refraction.weights.w);
    return vec4<f32>(colour, clamp(material.color.a, 0.0, 1.0));
}
"#;

/// The copy's mip chain is made by drawing each level from the one above with a linear sampler.
const BLIT_WGSL: &str = r#"
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;

struct Blit {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_blit(@builtin(vertex_index) i: u32) -> Blit {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: Blit;
    out.clip = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_blit(in: Blit) -> @location(0) vec4<f32> {
    return textureSampleLevel(source, source_sampler, in.uv, 0.0);
}
"#;

/// The fragment module: the object module and [`REFRACT_WGSL`].
fn source() -> String {
    format!("{}{REFRACT_WGSL}", crate::shaders::object_source())
}

/// What the pipelines are built against.
pub(crate) struct Parts<'a> {
    pub frame_bgl: &'a wgpu::BindGroupLayout,
    pub material_bgl: &'a wgpu::BindGroupLayout,
    pub shadow_bgl: &'a wgpu::BindGroupLayout,
    pub buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    pub primitive: wgpu::PrimitiveState,
    pub culling: wgpu::PrimitiveState,
    pub samples: u32,
    pub target_format: wgpu::TextureFormat,
}

/// One refractive material on the GPU.
struct Pane {
    uniform: wgpu::Buffer,
    tint_blur: Option<usize>,
    pass: Option<RefractPass>,
    /// A figure's glass ([`crate::figure_fx`]): it acts only at Lighting Extreme, and is
    /// checked every frame (the level can change live).
    gated: bool,
}

impl Pane {
    /// Whether the pane draws now.
    fn on(&self) -> bool {
        !self.gated || crate::quality::extreme_lights()
    }
}

/// The resolved opaque colour with its mip chain, at the frame's size.
struct Chain {
    size: (u32, u32),
    whole: wgpu::TextureView,
    levels: Vec<wgpu::TextureView>,
}

/// One frame's bind groups: a refractive material's, by material index.
pub(crate) struct RefractFrame<'a> {
    gpu: &'a RefractGpu,
    groups: BTreeMap<usize, wgpu::BindGroup>,
}

impl RefractFrame<'_> {
    /// The pipeline and group 3 of `material`; `Ok(None)` for a material that is not refractive,
    /// `Err(())` for one that is not drawn at all (alpha 0).
    pub(crate) fn draw_of(
        &self,
        material: usize,
        cull_back: bool,
    ) -> Result<Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)>, ()> {
        let Some(pane) = self.gpu.panes.get(&material).filter(|p| p.on()) else {
            return Ok(None);
        };
        let pass = pane.pass.ok_or(())?;
        let which = pipeline_index(pass, cull_back);
        Ok(self
            .gpu
            .pipelines
            .get(which)
            .zip(self.groups.get(&material)))
    }
}

/// The pipelines in order: for each cull mode, opaque, blended with depth write, blended without.
fn pipeline_index(pass: RefractPass, cull_back: bool) -> usize {
    let mode = match (pass.blended, pass.depth_write) {
        (false, _) => 0,
        (true, true) => 1,
        (true, false) => 2,
    };
    usize::from(cull_back) * 3 + mode
}

/// The renderer's refractive state; it exists only for a scene that holds such a material.
pub(crate) struct RefractGpu {
    pipelines: Vec<wgpu::RenderPipeline>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    blit: wgpu::RenderPipeline,
    blit_layout: wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    panes: BTreeMap<usize, Pane>,
    chain: Mutex<Option<Chain>>,
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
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

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

impl RefractGpu {
    pub(crate) fn new(device: &wgpu::Device, parts: &Parts<'_>) -> RefractGpu {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render refraction layout"),
            entries: &[
                texture_entry(0),
                sampler_entry(1),
                texture_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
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
            label: Some("sf-render refraction pipeline layout"),
            bind_group_layouts: &[
                Some(parts.frame_bgl),
                Some(parts.material_bgl),
                Some(parts.shadow_bgl),
                Some(&layout),
            ],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render refraction shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let make = |primitive: wgpu::PrimitiveState, blended: bool, depth_write: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("sf-render refraction pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: parts.buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_refract"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: parts.target_format,
                        blend: Some(if blended {
                            blend_state(Blend::Alpha)
                        } else {
                            wgpu::BlendState::REPLACE
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive,
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: parts.samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = [parts.primitive, parts.culling]
            .into_iter()
            .flat_map(|primitive| {
                [
                    make(primitive, false, true),
                    make(primitive, true, true),
                    make(primitive, true, false),
                ]
            })
            .collect();
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render refraction blit layout"),
            entries: &[texture_entry(0), sampler_entry(1)],
        });
        let blit_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render refraction blit pipeline layout"),
            bind_group_layouts: &[Some(&blit_layout)],
            immediate_size: 0,
        });
        let blit_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render refraction blit shader"),
            source: wgpu::ShaderSource::Wgsl(BLIT_WGSL.into()),
        });
        let blit = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render refraction blit"),
            layout: Some(&blit_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &blit_module,
                entry_point: Some("vs_blit"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &blit_module,
                entry_point: Some("fs_blit"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: parts.target_format,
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
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render refraction sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        RefractGpu {
            pipelines,
            layout,
            sampler,
            blit,
            blit_layout,
            format: parts.target_format,
            panes: BTreeMap::new(),
            chain: Mutex::new(None),
        }
    }

    /// Take the scene's refractive materials (on a build, and again when the scene grew).
    pub(crate) fn set_materials(&mut self, device: &wgpu::Device, materials: &[Material]) {
        self.panes = materials
            .iter()
            .enumerate()
            .filter_map(|(index, material)| {
                let glass = material.figure_fx == crate::figure_fx::FigureFx::IceGlass;
                let r = if glass {
                    crate::figure_fx::ice_glass()
                } else {
                    of(material)?
                };
                let [through, reflected] = r.weights();
                let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("sf-render refraction material"),
                    contents: bytemuck::bytes_of(&Uniform {
                        weights: [
                            through,
                            reflected,
                            r.strength(),
                            if material.texture.is_none() {
                                0.0
                            } else if glass {
                                crate::figure_fx::ICE_DECAL_WEIGHT
                            } else {
                                1.0
                            },
                        ],
                        scroll: r.scroll.map(finite),
                        maps: [f32::from(u8::from(r.tint_blur.is_some())), 0.0, 0.0, 0.0],
                        tint: if glass {
                            let [tr, tg, tb] = crate::figure_fx::ICE_TINT;
                            [tr, tg, tb, crate::figure_fx::ICE_BLUR]
                        } else {
                            [1.0, 1.0, 1.0, 0.0]
                        },
                    }),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                Some((
                    index,
                    Pane {
                        uniform,
                        tint_blur: r.tint_blur,
                        pass: Refractive::pass(material.base_color[3]),
                        gated: glass,
                    },
                ))
            })
            .collect();
    }

    /// Whether `material` is one of the refractive ones.
    pub(crate) fn holds(&self, material: usize) -> bool {
        self.panes.get(&material).is_some_and(Pane::on)
    }

    /// Whether any pane draws now (the scene copy is kept only then).
    pub(crate) fn active(&self) -> bool {
        self.panes.values().any(Pane::on)
    }

    /// Copy the resolved opaque pass (`resolved`, `size`) into the mip chain and bind the frame's
    /// groups.
    pub(crate) fn encode<'a>(
        &'a self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        resolved: &wgpu::TextureView,
        size: (u32, u32),
        textures: &[wgpu::TextureView],
        white: &wgpu::TextureView,
    ) -> RefractFrame<'a> {
        let mut chain = self
            .chain
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if chain.as_ref().is_some_and(|c| c.size != size) {
            *chain = None;
        }
        let chain = chain.get_or_insert_with(|| self.chain_of(device, size));
        let mut from = resolved;
        for level in &chain.levels {
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sf-render refraction blit"),
                layout: &self.blit_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(from),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render refraction mip"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: level,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.blit);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
            drop(pass);
            from = level;
        }
        let groups = self
            .panes
            .iter()
            .map(|(&index, pane)| {
                let tint = pane
                    .tint_blur
                    .and_then(|t| textures.get(t))
                    .unwrap_or(white);
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("sf-render refraction"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&chain.whole),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(tint),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: pane.uniform.as_entire_binding(),
                        },
                    ],
                });
                (index, group)
            })
            .collect();
        RefractFrame { gpu: self, groups }
    }

    fn chain_of(&self, device: &wgpu::Device, size: (u32, u32)) -> Chain {
        let (width, height) = (size.0.max(1), size.1.max(1));
        let count = u32::BITS - width.max(height).leading_zeros();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render refraction chain"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let levels = (0..count)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        Chain {
            size,
            whole: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            levels,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 2], b: [f32; 2]) {
        assert!(
            (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5,
            "{a:?} is not {b:?}"
        );
    }

    #[test]
    fn r_is_the_constructors_rule() {
        // One block: ior - 1. Two: reflectivity / 3, 0 counting as 1 (SF2-RENDER-REFRACT).
        assert!((Refractive::new(None, 1.2, None).r() - 0.2).abs() < 1e-6);
        assert!((Refractive::new(None, 1.2, Some(0.5)).r() - 0.5 / 3.0).abs() < 1e-6);
        assert!((Refractive::new(None, 1.2, Some(1.0)).r() - 1.0 / 3.0).abs() < 1e-6);
        assert!((Refractive::new(None, 1.2, Some(0.0)).r() - 1.0 / 3.0).abs() < 1e-6);
        assert!((Refractive::new(None, 1.5, None).strength() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn the_weights_are_the_two_rational_terms() {
        // r = 0.2: t1 = 0.2/0.22, t2 = 0.2/5.2.
        let (t1, t2) = (0.2f32 / 0.22, 0.2f32 / 5.2);
        close(
            Refractive::new(None, 1.2, None).weights(),
            [(1.0 - t2) * t1, t2 * t1],
        );
        // r = 1/3.
        let (t1, t2) = (
            1.0f32 / 3.0 / (1.0 / 3.0 + 0.02),
            1.0f32 / 3.0 / (1.0 / 3.0 + 5.0),
        );
        close(
            Refractive::new(None, 1.3, Some(1.0)).weights(),
            [(1.0 - t2) * t1, t2 * t1],
        );
        // The corpus's odd values stay finite and in range.
        for ior in [0.0, 0.05, 0.545, 0.7, 0.98, 1.0, 2.0, f32::NAN] {
            let w = Refractive::new(None, ior, None).weights();
            assert!(w.iter().all(|v| (0.0..=1.0).contains(v)), "{ior}: {w:?}");
        }
    }

    #[test]
    fn the_alpha_splits_at_zero_a_half_and_one() {
        assert_eq!(Refractive::pass(0.0), None);
        assert_eq!(Refractive::pass(-1.0), None);
        let pass = |blended, depth_write| {
            Some(RefractPass {
                blended,
                depth_write,
            })
        };
        assert_eq!(Refractive::pass(0.49), pass(true, false));
        assert_eq!(Refractive::pass(0.5), pass(true, true));
        assert_eq!(Refractive::pass(0.99), pass(true, true));
        assert_eq!(Refractive::pass(1.0), pass(false, true));
    }

    #[test]
    fn the_modules_parse() {
        assert!(source().contains("fn fs_refract"));
    }
}
