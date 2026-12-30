// SPDX-License-Identifier: GPL-3.0-or-later
//! The precipitation pass (RENDER-09, ours): rain and snow as world-space particles in a
//! wrapping volume around the camera, one instanced draw, every drop computed in the vertex
//! shader from its slot and the frame's clock — no buffers, no uploads, fully deterministic.
//!
//! The rules the owner set (RENDER-09-01):
//!
//! * **World coordinates.** A drop owns a fixed scatter point in a box centred on the camera's
//!   focus; the box's position reads the camera but never moves a drop — a drop stands at its
//!   world position from the moment it spawns until it wraps. The camera's movement wraps drops
//!   that leave the box to the far side, where the boundary fade has already taken their alpha
//!   to zero, so a fall always ends at the same world position: no curtain that moves with the
//!   camera (the round-32 review's finding), no screen-space streak layer.
//! * **Rain** is motion-blurred streaks along their own velocity (the fall sheared with the
//!   wind's own share), sized by distance so a streak reads at every zoom, shaded a wet grey
//!   that picks up the sun when it falls between the camera and the light (the refraction-ish
//!   read), and each one spends the last moments of its cycle as the impact: a ring on water, a
//!   puff of dry ground — where the drop landed, not where the camera looks.
//! * **Snow** is flakes with drift and tumble: each falls its own slow share, moves
//!   horizontally with the resolved wind (the frame's `wind` row, read-only — the wind's own
//!   lane owns that code), sways and spins, and fades out in the last stretch of its fall (the
//!   settled cover is the ground's, RENDER-09-02's map).
//! * **Cover** (RENDER-09-04): a top-down map of the scene's highest surface per cell
//!   ([`CoverMap`], built once from the static scene) hides the rain under roofs and tree
//!   crowns: a column whose landing cell is covered falls no drops and plays no splash.
//!
//! The ground a fall ends on is the water field (RENDER-01-15's per-texel
//! `(drawn ground, level, void)`): above a water surface the drop lands at the water's level,
//! over dry ground at the soil. The pass is depth-tested against the scene (a roof hides the
//! drops behind it) and blended over it, fogs its drops with the frame's own curve, and draws
//! nothing when the frame's weather has neither rain nor snow.

use crate::error::R;
use crate::math::Mat4;
use crate::scene::{NodeKind, Scene};
use crate::weather::Mix;

/// The near rain layer's slot count (ours, round 48, RENDER-09-11): drops in a 30-unit box just
/// ahead of the eye, the big close streaks of a low camera.
pub const RAIN_NEAR_SLOTS: u32 = 3072;
/// The mid rain layer's slot count (ours, RENDER-09-01): at full rain, 8192 columns over the
/// 120-unit side around the focus are a drop every 1.8 square units of ground.
pub const RAIN_SLOTS: u32 = 8192;
/// The far rain layer's slot count (ours, round 48): the curtain over a 360-unit box ahead of the
/// focus, thin streaks drawn at their pixel coverage.
pub const RAIN_FAR_SLOTS: u32 = 8192;
/// The splash layer's slot count (ours, round 48): impacts scattered over the ground around the
/// focus, two instances each (the ring and the crown).
pub const SPLASH_SLOTS: u32 = 4096;
/// The snow's slot count (ours, RENDER-09-01).
pub const SNOW_SLOTS: u32 = 4096;
/// The instance ranges' starts (the shader's `*_BASE`): near, mid, far, splashes, snow.
pub const MID_BASE: u32 = RAIN_NEAR_SLOTS;
pub const FAR_BASE: u32 = MID_BASE + RAIN_SLOTS;
pub const SPLASH_BASE: u32 = FAR_BASE + RAIN_FAR_SLOTS;
pub const SNOW_BASE: u32 = SPLASH_BASE + SPLASH_SLOTS * 2;

/// The rain's quality setting (ours, round 48, RENDER-09-11): how many of the layers' slots draw.
/// The surfaces (wetness, puddles, ripples) are the same at every setting; `Off` keeps the
/// weather's sky and surfaces and draws no drop (the video setting's row turns all of it off).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RainQuality {
    /// No drops or splashes.
    Off,
    /// The mid layer and the far curtain at half their slots, half the splashes, no near layer.
    Low,
    /// Every layer (the default).
    #[default]
    High,
}

impl RainQuality {
    /// The setting `OPENFORCE_RAIN` asks for (`off`/`low`/`high`), else the default (a
    /// measuring aid like `OPENFORCE_CLOUDS`).
    pub fn from_env() -> Self {
        match std::env::var("OPENFORCE_RAIN")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "off" | "0" => RainQuality::Off,
            "low" | "1" => RainQuality::Low,
            _ => RainQuality::High,
        }
    }
}
/// Whether the pass skips the scene's depth test: `OPENFORCE_RAIN_NODEPTH=1` draws every drop
/// over the scene whatever stands in front of it - the A/B of RND-05's depth test (a measuring
/// aid like `OPENFORCE_RAIN`).
pub fn no_depth_test() -> bool {
    std::env::var("OPENFORCE_RAIN_NODEPTH").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// The rain drop's terminal fall speed, world units a second (ours; a stylised fast fall).
pub const RAIN_FALL: f32 = 38.0;
/// The rain's gravity, world units a second squared (ours, RENDER-09-08): the fall
/// accelerates from `RAIN_V0_SHARE * RAIN_FALL` to `RAIN_FALL` and holds there.
pub const RAIN_G: f32 = 60.0;
/// The share of the terminal speed a rain drop already falls at when it spawns (ours).
pub const RAIN_V0_SHARE: f32 = 0.45;
/// The snow flake's fall speed, world units a second (ours).
pub const SNOW_FALL: f32 = 2.6;
/// The wrapping volume's side, world units (ours): the box of weather that follows the
/// camera's focus. At the standard zoom the view's near ground (about 75 x 45 units at the
/// focus) stays inside the unfaded core; the far, foggy part of a tilted view thins out.
pub const VOLUME_SIDE: f32 = 120.0;
/// The share of the half side the boundary fade covers (ours): a drop fades out over this
/// margin before it wraps, so a camera pan never pops a flake in or out inside the view.
pub const VOLUME_FADE: f32 = 0.22;
/// How long one splash plays, seconds (ours).
pub const SPLASH_LIFE: f32 = 0.25;
/// A splash ring's full radius, world units (ours).
pub const SPLASH_RADIUS: f32 = 0.6;
/// How far above its landing a rain drop spawns and falls (ours, RENDER-09-08): the fall's
/// span, covered exactly by the time the splash begins.
pub const RAIN_SPAN: f32 = 40.0;
/// The world units of one map cell (CAM-01, `gpu::CELL_UNITS`; the WGSL carries the same).
pub const FIELD_CELL: f32 = 1.4;

/// The volume position of a slot with the scatter `s` in `0..1`², the wind's world drift
/// `advect`, around the focus `centre`: the drop's world `x/z` and the share of its alpha that
/// survives the boundary fade. The Rust mirror of the shader's own functions (the test reads
/// them; the WGSL keeps the same constants).
pub fn volume_home(s: [f32; 2], advect: [f32; 2], centre: [f32; 2]) -> ([f32; 2], f32) {
    let wrap = |v: f32| -> f32 {
        let h = VOLUME_SIDE * 0.5;
        ((v + h) % VOLUME_SIDE + VOLUME_SIDE) % VOLUME_SIDE - h
    };
    let rel = [
        wrap(s[0] * VOLUME_SIDE + advect[0] - centre[0]),
        wrap(s[1] * VOLUME_SIDE + advect[1] - centre[1]),
    ];
    let home = [centre[0] + rel[0], centre[1] + rel[1]];
    let margin = VOLUME_SIDE * 0.5 * VOLUME_FADE;
    let fade = |v: f32| {
        let t = ((VOLUME_SIDE * 0.5 - v.abs()) / margin).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    (home, fade(rel[0]) * fade(rel[1]))
}

/// The Rust mirror of the shader's closed-form fall (RENDER-09-08): the distance a drop has
/// covered `tau` seconds into a fall that accelerates from `v0` under gravity `g` towards the
/// terminal speed `vt`, and the time a fall needs to cover `span`. The test reads them; the
/// WGSL keeps the same constants.
pub fn fall_distance(tau: f32, v0: f32, g: f32, vt: f32) -> f32 {
    let t_vt = ((vt - v0) / g.max(0.001)).max(0.0);
    if tau <= t_vt {
        v0 * tau + 0.5 * g * tau * tau
    } else {
        v0 * t_vt + 0.5 * g * t_vt * t_vt + vt * (tau - t_vt)
    }
}

/// The time a fall from the spawn speed `v0` under gravity `g` towards `vt` needs to cover
/// `span` — the cycle's fall, after which the splash plays.
pub fn fall_time(span: f32, v0: f32, g: f32, vt: f32) -> f32 {
    let t_vt = ((vt - v0) / g.max(0.001)).max(0.0);
    let d_vt = v0 * t_vt + 0.5 * g * t_vt * t_vt;
    if span <= d_vt {
        (-v0 + (v0 * v0 + 2.0 * g * span).sqrt()) / g.max(0.001)
    } else {
        t_vt + (span - d_vt) / vt
    }
}

/// The length a rain streak may keep when its lower tip must stop at the surface the drop falls
/// into (RND-05): `height` is the drop centre's height over its landing, `down` the streak's
/// downward share (`-dir.y`, `0..=1`). The tip hangs `length/2 x down` under the centre, so the
/// longest streak that still ends at the surface is `2 x height / down`. The WGSL `rain_drop`
/// carries the same rule (`RND-05`).
pub fn streak_len_at_surface(length: f32, height: f32, down: f32) -> f32 {
    if length <= 0.0 || height <= 0.0 || length.is_nan() || height.is_nan() {
        return 0.0;
    }
    length.min(2.0 * height / down.max(0.05))
}

/// The pass's pipeline and its bind group (the frame uniform, the water field, the cover map,
/// the terrain's heights).
pub struct PrecipGpu {
    pub pipeline: wgpu::RenderPipeline,
    /// The pass's group(1): the water field, the cover map and the terrain's heights.
    pub bind_group: wgpu::BindGroup,
    /// The pass's own row (`RainPass`): the target's size in pixels.
    params: wgpu::Buffer,
    /// The size last written (the row is written only when it changes).
    written: std::sync::Mutex<[u32; 2]>,
    /// Kept alive for the bind group.
    _cover: CoverMap,
    /// Kept alive for the bind group.
    _ground: GroundMap,
}

impl PrecipGpu {
    pub fn new(
        device: &wgpu::Device,
        frame_bgl: &wgpu::BindGroupLayout,
        field_view: &wgpu::TextureView,
        cover: CoverMap,
        ground: GroundMap,
        target_format: wgpu::TextureFormat,
        samples: u32,
    ) -> R<Self> {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render precipitation shader"),
            source: wgpu::ShaderSource::Wgsl(precip_source().into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render precipitation ground layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render precipitation cover sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render precipitation pass"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("sf-render precipitation pipeline layout"),
                    bind_group_layouts: &[Some(frame_bgl), Some(&bgl)],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_drop"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_drop"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                // The scene's depth hides the drops behind a hill, a roof or the water's front
                // surface (RND-05). `OPENFORCE_RAIN_NODEPTH=1` is the A/B: the pass draws every
                // drop over the scene, so a capture pair shows what the depth test withholds.
                depth_compare: Some(if crate::precip::no_depth_test() {
                    wgpu::CompareFunction::Always
                } else {
                    wgpu::CompareFunction::LessEqual
                }),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render precipitation pass row"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render precipitation ground"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(field_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&cover.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&ground.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        Ok(PrecipGpu {
            pipeline,
            bind_group,
            params,
            written: std::sync::Mutex::new([0, 0]),
            _cover: cover,
            _ground: ground,
        })
    }
}

impl PrecipGpu {
    /// Write the pass's row for a target of width x height pixels (only when it changed).
    pub fn set_viewport(&self, queue: &wgpu::Queue, width: u32, height: u32) {
        let mut written = self
            .written
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *written == [width, height] {
            return;
        }
        *written = [width, height];
        let mut bytes = Vec::with_capacity(16);
        for v in [width as f32, height as f32, 0.0f32, 0.0] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        queue.write_buffer(&self.params, 0, &bytes);
    }
}

/// The pass's instance ranges (one draw each) when the frame's weather shows any over the
/// camera's view: the rain's layers and splashes only with rain, the snow only with snow, each
/// layer cut to the quality's share; the slots gate themselves by density inside the shader.
pub fn draw_ranges(mix: &Mix, quality: RainQuality) -> Vec<std::ops::Range<u32>> {
    let mut ranges = Vec::new();
    if mix.rain >= 0.002 {
        let (near, mid, far, splash) = match quality {
            RainQuality::Off => (0, 0, 0, 0),
            RainQuality::Low => (0, RAIN_SLOTS / 2, RAIN_FAR_SLOTS / 2, SPLASH_SLOTS / 2),
            RainQuality::High => (RAIN_NEAR_SLOTS, RAIN_SLOTS, RAIN_FAR_SLOTS, SPLASH_SLOTS),
        };
        for (base, count) in [
            (0, near),
            (MID_BASE, mid),
            (FAR_BASE, far),
            (SPLASH_BASE, splash * 2),
        ] {
            if count > 0 {
                ranges.push(base..base + count);
            }
        }
    }
    if mix.snow >= 0.002 {
        ranges.push(SNOW_BASE..SNOW_BASE + SNOW_SLOTS);
    }
    ranges
}

/// The pass's whole source: the map's wind field (the shared WGSL the crowns sway with,
/// RENDER-04) and the pass itself.
pub fn precip_source() -> String {
    format!("{}\n{}", crate::shaders::wind_field_wgsl(), PRECIP_WGSL)
}

/// The scene's top-down cover (RENDER-09-04, ours): per map cell, the world height of the
/// highest static surface above it — a roof, a tree's crown, a rock shelf. Built once from the
/// scene's objects and their transforms (the static placements never move; figures are not
/// covers, they stand in the rain). A cell with no cover reads -1000, far below any ground.
///
/// The precipitation pass reads it and withholds the drops of a covered column: no rain under
/// a roof or a crown. Limitations the spec states (RENDER-09-04): it is built once, when the
/// renderer is made, from the objects placed then (an object a script places later shelters
/// nothing); a cover is the object's bounding box, so the rain stops on a rectangle around a
/// crown or a roof rather than on its outline, and a swaying crown is its rest pose.
pub struct CoverMap {
    pub view: wgpu::TextureView,
    /// Kept alive for the view.
    _texture: wgpu::Texture,
}

/// The terrain's own heights as the precipitation pass reads them (RENDER-09-07, ours): one
/// texel per map cell, the cell's world height, so a drop lands on the ground the camera sees —
/// a hill, a bank, a cliff top — instead of on the water field's coarse level (which is the
/// water's surface, and stood at 0 where no water was drawn, so drops fell through the land).
pub struct GroundMap {
    pub view: wgpu::TextureView,
    /// Kept alive for the view.
    _texture: wgpu::Texture,
}

/// The world height of every map cell (`side * side` u16 heights at the terrain's scale), or
/// `None` for a map without a height field.
pub fn ground_heights(
    side: u32,
    heights: &[u16],
    scale: crate::terrain::TerrainScale,
) -> Option<Vec<f32>> {
    if side < 2 || heights.is_empty() {
        return None;
    }
    let cells = (side as usize) * (side as usize);
    let mut out = Vec::with_capacity(cells);
    for i in 0..cells {
        let h = heights.get(i).or(heights.last()).copied().unwrap_or(0);
        out.push(f32::from(h) * scale.height_scale);
    }
    Some(out)
}

impl GroundMap {
    /// The map's own heights on the device (R32Float, one texel a map cell), or a 1x1 texel
    /// the shader reads as "no terrain" (the water field's level stands then).
    pub fn build(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        side: u32,
        heights: &[u16],
        scale: crate::terrain::TerrainScale,
    ) -> GroundMap {
        let (side, heights) = match ground_heights(side, heights, scale) {
            Some(h) => (side, h),
            None => (1, vec![0.0]),
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render precipitation ground"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut bytes = Vec::with_capacity(heights.len() * 4);
        for h in &heights {
            bytes.extend_from_slice(&h.to_le_bytes());
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(side * 4),
                rows_per_image: Some(side),
            },
            wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
        );
        GroundMap {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            _texture: texture,
        }
    }
}

/// The widest footprint, in cells per side, an object may shelter (ours): a long wall or a
/// cliff mesh turned on the diagonal has an axis-aligned box far larger than what it roofs, so
/// boxes past this are not covers (the rain falls beside them as in the open).
pub const COVER_MAX_CELLS: i32 = 24;
/// How far above the ground (world units) an object's top must rise to count as a cover: a
/// mat, a decal or a low stone shelters nothing (ours).
pub const COVER_MIN_RISE: f32 = 0.9;

/// The top-down cover heights over `side * side` cells of `cell` world units (RENDER-09-04):
/// per cell the highest static object's top, -1000 where nothing covers; `None` when nothing
/// covers anywhere. Device-less, so the rule is testable.
pub fn cover_heights(scene: &Scene, transforms: &[Mat4], side: u32, cell: f32) -> Option<Vec<f32>> {
    if side == 0 || cell.is_nan() || cell <= 0.0 {
        return None;
    }
    let cells = (side as usize) * (side as usize);
    let mut cover = vec![-1000.0f32; cells];
    let mut covered = false;
    for (model, node) in transforms.iter().zip(&scene.nodes) {
        if node.kind != NodeKind::Object {
            continue;
        }
        let Some((lo, hi)) = scene.meshes.get(node.mesh).and_then(|m| m.bounds()) else {
            continue;
        };
        // The world-space box from the mesh bounds' eight transformed corners.
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for k in 0..8u8 {
            let corner = crate::math::Vec3::new(
                if k & 1 == 0 { lo.x } else { hi.x },
                if k & 2 == 0 { lo.y } else { hi.y },
                if k & 4 == 0 { lo.z } else { hi.z },
            );
            let p = model.transform_point(corner);
            for ((lo, hi), v) in min.iter_mut().zip(max.iter_mut()).zip([p.x, p.y, p.z]) {
                *lo = lo.min(v);
                *hi = hi.max(v);
            }
        }
        let [x0, y0, z0] = min;
        let [x1, y1, z1] = max;
        // A NaN box (a degenerate transform) fails this too.
        if y1 - y0 < COVER_MIN_RISE || (y1 - y0).is_nan() {
            continue;
        }
        let (from_x, from_z) = (
            (x0 / cell).floor().max(0.0) as i32,
            (z0 / cell).floor().max(0.0) as i32,
        );
        let (to_x, to_z) = (
            ((x1 / cell).floor() as i32).min(side as i32 - 1),
            ((z1 / cell).floor() as i32).min(side as i32 - 1),
        );
        if to_x - from_x >= COVER_MAX_CELLS || to_z - from_z >= COVER_MAX_CELLS {
            continue;
        }
        for z in from_z..=to_z {
            for x in from_x..=to_x {
                let at = (z as usize) * side as usize + x as usize;
                if let Some(slot) = cover.get_mut(at) {
                    if *slot < y1 {
                        *slot = y1;
                        covered = true;
                    }
                }
            }
        }
    }
    covered.then_some(cover)
}

impl CoverMap {
    /// The cover of the scene's static objects (`side` the map's cell side, `cell` the world
    /// units of one cell), or a 1x1 texel the shader reads as "no cover" when nothing covers.
    pub fn build(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        transforms: &[Mat4],
        side: u32,
        cell: f32,
    ) -> CoverMap {
        let (side, cover) = match cover_heights(scene, transforms, side, cell) {
            Some(cover) => (side, cover),
            None => (1, vec![-1000.0]),
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render precipitation cover"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut bytes = Vec::with_capacity(cover.len() * 2);
        for h in &cover {
            bytes.extend_from_slice(&half(*h).to_le_bytes());
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(side * 2),
                rows_per_image: Some(side),
            },
            wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
        );
        CoverMap {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            _texture: texture,
        }
    }
}

/// f32 to binary16 bits (the cover's texel format; saturates out of range, zeroes a NaN).
fn half(v: f32) -> u16 {
    let v = if v.is_finite() { v } else { 0.0 };
    let v = v.clamp(-65504.0, 65504.0);
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let magnitude = bits & 0x7fff_ffff;
    if magnitude >= 0x4780_0000 {
        return sign | 0x7bff;
    }
    if magnitude < 0x3880_0000 {
        if magnitude < 0x3300_0000 {
            return sign;
        }
        let e8 = (magnitude >> 23) as i32;
        let m = (magnitude & 0x007f_ffff) | 0x0080_0000;
        return sign | (m >> (126 - e8)) as u16;
    }
    let e = ((magnitude >> 23) as i32 - 127 + 15) as u32;
    let m = (magnitude >> 13) & 0x03ff;
    sign | ((e << 10) as u16) | m as u16
}

/// The precipitation shader (ours, RENDER-09). The frame copy mirrors the uniform row for row
/// up to `weather` — the rows are positional, a short copy reads every later row shifted.
pub const PRECIP_WGSL: &str = r#"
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
    cloud_deck: vec4<f32>,
    wind: vec4<f32>,
    wind_gust: vec4<f32>,
    gushes: array<vec4<f32>, 4>,
    light_pos: array<vec4<f32>, 64>,
    light_colour: array<vec4<f32>, 64>,
    bounce: vec4<f32>,
    exposure: vec4<f32>,
    shafts: vec4<f32>,
    reflection: vec4<f32>,
    // The weather: the rain over the camera's view (x), the snow (y), the water's darkening
    // (z), the ground's snow cover (w).
    weather: vec4<f32>,
};
@group(0) @binding(0) var<uniform> frame: Frame;

// The water field's ground: per texel `(drawn ground, level, void, 0)`, world units, one texel
// a map cell; loaded, not sampled (it is written with `Rgba32Float`).
@group(1) @binding(0) var field: texture_2d<f32>;
// The scene's top-down cover (RENDER-09-04): per texel, the world height of the highest
// static surface above the cell; -1000 where the sky reaches the ground.
@group(1) @binding(1) var cover: texture_2d<f32>;
@group(1) @binding(2) var cover_sampler: sampler;
// The terrain's own heights (RENDER-09-07): one texel a map cell, the cell's world height; a
// 1x1 texel means "no terrain" and the water field's level stands.
@group(1) @binding(3) var ground: texture_2d<f32>;
// The pass's own row (round 48, RENDER-09-11): the target's size in pixels (x, y), so a far
// streak keeps a minimum pixel width with its coverage as alpha instead of aliasing away.
struct RainPass {
    viewport: vec4<f32>,
};
@group(1) @binding(4) var<uniform> rain_pass: RainPass;

// The numbers below repeat the Rust constants of the same names (RENDER-09).
// The rain's three depth layers (round 48): the near drops around the eye, the mid volume
// around the focus, the far curtain; then the splash layer (two instances a splash) and snow.
const RAIN_NEAR_SLOTS: u32 = 3072;
const RAIN_SLOTS: u32 = 8192;
const RAIN_FAR_SLOTS: u32 = 8192;
const SPLASH_SLOTS: u32 = 4096;
const SNOW_SLOTS: u32 = 4096;
const MID_BASE: u32 = 3072;
const FAR_BASE: u32 = 11264;
const SPLASH_BASE: u32 = 19456;
const SNOW_BASE: u32 = 27648;
const RAIN_FALL: f32 = 38.0;
const SNOW_FALL: f32 = 2.6;
const VOLUME_SIDE: f32 = 120.0;
const VOLUME_FADE: f32 = 0.22;
const NEAR_SIDE: f32 = 30.0;
const NEAR_FADE: f32 = 0.3;
const FAR_SIDE: f32 = 360.0;
const FAR_FADE: f32 = 0.2;
const SPLASH_SIDE: f32 = 80.0;
const SPLASH_LIFE: f32 = 0.25;
const FIELD_CELL: f32 = 1.4;
// How high above its ground a drop's column spawns, world units: the fall the drop repeats.
const RAIN_SPAN: f32 = 40.0;
const SNOW_SPAN: f32 = 30.0;
/// The rain's gravity (world units a second squared) and the share of its terminal speed a
/// drop already falls at when it spawns (RENDER-09-08): the fall accelerates from there.
const RAIN_G: f32 = 60.0;
const RAIN_V0_SHARE: f32 = 0.45;
// How much of the wind's world drift (the deck's accumulated offset, world units) advects the
// volume: the drops keep their world position, the field they live in crawls with the wind.
const RAIN_ADVECT: f32 = 0.30;
const SNOW_ADVECT: f32 = 0.12;
// The streak's world width per world unit of eye distance and its motion blur: the length is
// the drop's speed times this exposure (seconds).
const RAIN_WIDTH_PER_DIST: f32 = 0.0021;
const RAIN_EXPOSURE: f32 = 0.026;
// The share of the wind's speed a falling drop is carried at (round 48).
const RAIN_WIND_SHARE: f32 = 0.95;
// The thinnest a streak is drawn, pixels; a thinner one keeps this width at its coverage.
const RAIN_MIN_PX: f32 = 1.25;
// The encoding the land's fog is mixed in (`shaders.rs` GAMMA).
const FOG_GAMMA: f32 = 2.2;
// The last share of the fog's visibility a drop goes out over: behind it may be the sky, which has
// not the fog's colour. A drop in thinner fog keeps its veil.
const FOG_LAST: f32 = 0.15;

struct Drop {
    @builtin(position) clip: vec4<f32>,
    @location(0) colour: vec3<f32>,
    @location(1) alpha: f32,
    // The sprite's shape the fragment reads: (mode, phase) - 0 a falling streak, 1 a water
    // ring, 2 a ground ring, 3 a flake, 4 a splash crown (its droplets by the phase).
    @location(2) effect: vec2<f32>,
    // The corner's centred offset in splash radii (the ring reads its radius from it).
    @location(3) corner: vec2<f32>,
    // The quad's own centred corner, for the fragment's soft edges.
    @location(4) edge: vec2<f32>,
};

fn no_drop() -> Drop {
    return Drop(vec4<f32>(0.0, 0.0, -2.0, 1.0), vec3<f32>(0.0), 0.0, vec2<f32>(0.0), vec2<f32>(0.0), vec2<f32>(0.0));
}

// A slot's private random number for one purpose (`salt`), `0..1`: an integer hash (PCG's
// output permutation), so the slots' scatter points carry no lattice or line pattern.
fn hash(slot: u32, salt: u32) -> f32 {
    var x = slot * 747796405u + salt * 2891336453u + 1u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    x = (x >> 22u) ^ x;
    return f32(x >> 8u) / 16777216.0;
}

// The wrap to inside a volume centred on the camera (RENDER-09-01): the result is in
// [-half, half), so a drop's world position is stable until it leaves the box.
fn wrap_centred(v: f32, extent: f32) -> f32 {
    let h = extent * 0.5;
    return ((v + h) % extent + extent) % extent - h;
}

// The boundary fade of a wrapped offset (the Rust `volume_home` mirrors this).
fn edge_fade(rel: f32, extent: f32, fade: f32) -> f32 {
    let margin = extent * 0.5 * fade;
    let t = clamp((extent * 0.5 - abs(rel)) / margin, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// The volume position of a slot: its scatter point plus the wind's drift, wrapped around the
// layer's centre. The drop's world x/z is stable while it stays in the box.
fn volume_home(s: vec2<f32>, advect: vec2<f32>, centre: vec2<f32>, side: f32, fade: f32) -> vec3<f32> {
    let rel_x = wrap_centred(s.x * side + advect.x - centre.x, side);
    let rel_z = wrap_centred(s.y * side + advect.y - centre.y, side);
    return vec3<f32>(centre.x + rel_x, centre.y + rel_z,
        edge_fade(rel_x, side, fade) * edge_fade(rel_z, side, fade));
}

// The fog's visibility at an eye distance, the frame's own shifted curve (as COMMON_WGSL's
// `fog_visibility`): the drops vanish into the fog like everything they fall past.
fn drop_fog(dist: f32) -> f32 {
    if (frame.fog_colour.w < 0.5) {
        return 1.0;
    }
    let a = frame.fog_a.x;
    let b = frame.fog_a.y;
    let c = frame.fog_a.z;
    let d = frame.fog_a.w;
    let e = frame.fog_b.x;
    var v = select(
        c + (e - c) * (dist - b) / max(d - b, 0.001),
        1.0 + (c - 1.0) * (dist - a) / max(b - a, 0.001),
        dist < b,
    );
    return clamp(v, 0.0, 1.0);
}

// A linear colour through the fog with the visibility `v` left, as COMMON_WGSL's `fog_over`: the
// fog colour is an encoded one, so the mix is made there. A drop the fog has taken then has the
// very colour of the land the fog has taken behind it.
fn fogged(colour: vec3<f32>, v: f32) -> vec3<f32> {
    let encoded = pow(max(colour, vec3<f32>(0.0)), vec3<f32>(1.0 / FOG_GAMMA));
    return pow(mix(frame.fog_colour.rgb, encoded, v), vec3<f32>(FOG_GAMMA));
}

// The ground (x) and the water's level (y) at a world point, bilinear over the field's four
// texels; the world past the field is very deep.
fn field_level(p: vec2<f32>) -> vec2<f32> {
    let size = textureDimensions(field);
    let g = p / FIELD_CELL;
    if (g.x < 0.0 || g.y < 0.0 || g.x >= f32(size.x) - 1.0 || g.y >= f32(size.y) - 1.0) {
        return vec2<f32>(-1000.0, 0.0);
    }
    let base = floor(g);
    let f = g - base;
    let c = vec2<i32>(base);
    let a = textureLoad(field, c, 0);
    let b = textureLoad(field, c + vec2<i32>(1, 0), 0);
    let d = textureLoad(field, c + vec2<i32>(0, 1), 0);
    let e = textureLoad(field, c + vec2<i32>(1, 1), 0);
    let x = mix(a.x, b.x, f.x);
    let y = mix(a.y, b.y, f.x);
    return vec2<f32>(mix(x, mix(d.x, e.x, f.x), f.y), mix(y, mix(d.y, e.y, f.y), f.y));
}

// How covered a landing cell is, `0..1`: the cover map's top against the ground's, a soft
// step so a covered cell's edge lets the rain thin out instead of stopping on a line.
fn covered(p: vec2<f32>, surface: f32) -> f32 {
    let size = vec2<f32>(textureDimensions(cover));
    if (size.x <= 1.0) {
        return 0.0;
    }
    let uv = p / (size * FIELD_CELL);
    let top = textureSampleLevel(cover, cover_sampler, uv, 0.0).r;
    return smoothstep(surface + 0.35, surface + 1.1, top);
}

// The terrain's own height at a world point (RENDER-09-07), bilinear over the map's cell
// centres; -1000 past the map and where no terrain was uploaded.
fn terrain_height(p: vec2<f32>) -> f32 {
    let size = textureDimensions(ground);
    if (size.x <= 1) {
        return -1000.0;
    }
    let g = p / FIELD_CELL;
    if (g.x < 0.0 || g.y < 0.0 || g.x >= f32(size.x) - 1.0 || g.y >= f32(size.y) - 1.0) {
        return -1000.0;
    }
    let base = floor(g);
    let f = g - base;
    let c = vec2<i32>(base);
    let a = textureLoad(ground, c, 0).r;
    let b = textureLoad(ground, c + vec2<i32>(1, 0), 0).r;
    let d = textureLoad(ground, c + vec2<i32>(0, 1), 0).r;
    let e = textureLoad(ground, c + vec2<i32>(1, 1), 0).r;
    return mix(mix(a, b, f.x), mix(d, e, f.x), f.y);
}

// Where a fall ends at a world point (RENDER-09-07): the terrain's own height where the map
// has one (a hill, a bank, a cliff top), the water's level where the field draws water over
// it, and the field's soil where neither (a scene without a terrain). `y` is the height and
// `z` the water's share there (1 over a lake or the sea, 0 on dry ground).
fn landing(p: vec2<f32>) -> vec3<f32> {
    let hit = field_level(p);
    let water = hit.y > hit.x + 0.01;
    let soil = select(hit.x, hit.y, water);
    let land = terrain_height(p);
    if (land < -900.0) {
        return vec3<f32>(soil, land, select(0.0, 1.0, water));
    }
    return vec3<f32>(max(land, soil), land, select(0.0, 1.0, water));
}

// The rain's fall, closed form: gravity `g` from the spawn speed `v0` towards the terminal
// speed `vt`. `fall_distance` is the distance covered after `tau` seconds; `fall_time` is
// when the fall has covered `span` (where the splash begins). Both are pure: the drops are
// stateless functions of the frame's clock (RENDER-09-08).
fn fall_distance(tau: f32, v0: f32, g: f32, vt: f32) -> f32 {
    let t_vt = max((vt - v0) / max(g, 0.001), 0.0);
    if (tau <= t_vt) {
        return v0 * tau + 0.5 * g * tau * tau;
    }
    return v0 * t_vt + 0.5 * g * t_vt * t_vt + vt * (tau - t_vt);
}

fn fall_time(span: f32, v0: f32, g: f32, vt: f32) -> f32 {
    let t_vt = max((vt - v0) / max(g, 0.001), 0.0);
    let d_vt = v0 * t_vt + 0.5 * g * t_vt * t_vt;
    if (span <= d_vt) {
        return (-v0 + sqrt(v0 * v0 + 2.0 * g * span)) / max(g, 0.001);
    }
    return t_vt + (span - d_vt) / vt;
}

// The horizontal wind a drop falls through (round 48, RENDER-09-11): the frame's resolved wind
// scaled by the map's gust field at the drop's column - the same field the crowns, the grass and
// the water sway with (`wind_gust_at`, RENDER-04) - by the weather's gustiness, plus the spell
// gushes' outward push. Sampled once per fall (at the fall's start), so a drop keeps one
// straight slant and lands where it was aimed while the slant swings from fall to fall.
fn rain_wind(p: vec2<f32>, t: f32) -> vec2<f32> {
    let base = frame.wind.xy * frame.wind.w;
    let g = wind_gust_at(p.x, p.y, t);
    let k = mix(1.0, g, clamp(0.35 + frame.wind_gust.x * 1.3, 0.0, 1.0));
    var v = base * k;
    for (var i = 0u; i < 4u; i = i + 1u) {
        let gush = frame.gushes[i];
        if (gush.z <= 0.0) {
            continue;
        }
        let d = p - gush.xy;
        let dist = length(d);
        let reach = gush.z * 1.6;
        if (dist < reach && dist > 0.01) {
            v = v + d / dist * gush.w * 9.0 * (1.0 - dist / reach);
        }
    }
    return v * RAIN_WIND_SHARE;
}

// The colour of water in the air at a point (round 48): the scene's own light on a grey-blue
// drop, half the sky's (the fog colour's) tint it refracts, a bright forward scatter where the
// drop hangs between the eye and the sun, then the frame's fog over it. `w` is the fog's
// visibility, which the alpha keeps a share of (rain still reads as a veil in the haze).
fn rain_colour(view: vec3<f32>, dist: f32) -> vec4<f32> {
    let sun = normalize(frame.sun_dir.xyz);
    let light = clamp(frame.ambient.rgb + frame.directed.rgb * 0.45, vec3<f32>(0.04), vec3<f32>(1.4));
    let water = vec3<f32>(0.62, 0.67, 0.74) * light * 1.1;
    let toward = pow(clamp(dot(view, sun), 0.0, 1.0), 6.0) * clamp(sun.y * 4.0, 0.0, 1.0);
    var c = mix(water, frame.fog_colour.rgb, 0.3) + frame.sun_colour.rgb * toward * 0.6;
    let fogv = drop_fog(dist);
    return vec4<f32>(fogged(c, fogv), fogv);
}

// A motion-blurred streak's corner (round 48): the quad is built in screen pixels from the
// projected tip and tail of the drop's world velocity (the owner's RPG review: what the eye
// sees is the projected motion), at least RAIN_MIN_PX wide and 3 px long; a streak thinner than
// that keeps the minimum and carries its true width as coverage (`w`), so the far curtain fades
// smoothly instead of shimmering. The depth is the centre's.
fn streak_corner(centre: vec3<f32>, dir: vec3<f32>, len: f32, width: f32, q: vec2<f32>) -> vec4<f32> {
    let c = frame.view_proj * vec4<f32>(centre, 1.0);
    let a = frame.view_proj * vec4<f32>(centre + dir * len * 0.5, 1.0);
    let b = frame.view_proj * vec4<f32>(centre - dir * len * 0.5, 1.0);
    if (a.w <= 0.05 || b.w <= 0.05 || c.w <= 0.05) {
        return vec4<f32>(0.0, 0.0, -2.0, 0.0);
    }
    let size = max(rain_pass.viewport.xy, vec2<f32>(1.0));
    let px = 2.0 / size;
    let an = a.xy / a.w;
    let bn = b.xy / b.w;
    let along_px = (an - bn) / px;
    var len_px = length(along_px);
    let dir_px = select(vec2<f32>(0.0, -1.0), along_px / max(len_px, 1e-4), len_px > 1e-4);
    let across_px = vec2<f32>(-dir_px.y, dir_px.x);
    let true_px = width / max(c.w, 0.05) / max(frame.sky_misc.w, 0.05) * size.y * 0.5;
    let width_px = max(true_px, RAIN_MIN_PX);
    let coverage = clamp(true_px / RAIN_MIN_PX, 0.04, 1.0);
    len_px = max(len_px, 3.0);
    let mid = (an + bn) * 0.5;
    let ndc = mid + (dir_px * q.y * len_px + across_px * q.x * width_px) * px;
    return vec4<f32>(ndc, c.z / c.w, coverage);
}

// A falling rain drop of one of the three layers.
fn rain_drop(i: u32, q: vec2<f32>) -> Drop {
    let t = frame.eye.w;
    let rain = frame.weather.x;
    let fwd = frame.cam_forward.xz;
    let fwd_flat = select(vec2<f32>(0.0, 1.0), normalize(fwd), length(fwd) > 1e-3);
    let focus = frame.eye.xyz + frame.cam_forward.xyz * frame.cam_forward.w;
    // The layer: its slots, its volume and its look.
    var layer = 1u;
    var slot = i - MID_BASE;
    var slots = f32(RAIN_SLOTS);
    var side = VOLUME_SIDE;
    var fade = VOLUME_FADE;
    var strength = 0.5;
    var centre = focus.xz;
    if (i < MID_BASE) {
        layer = 0u;
        slot = i;
        slots = f32(RAIN_NEAR_SLOTS);
        side = NEAR_SIDE;
        fade = NEAR_FADE;
        strength = 0.4;
        centre = frame.eye.xz + fwd_flat * NEAR_SIDE * 0.3;
    } else if (i >= FAR_BASE) {
        layer = 2u;
        slot = i - FAR_BASE;
        slots = f32(RAIN_FAR_SLOTS);
        side = FAR_SIDE;
        fade = FAR_FADE;
        strength = 0.4;
        centre = focus.xz + fwd_flat * FAR_SIDE * 0.22;
    }
    // A slot gates itself by its rank against the density: a growing rain shades in slot by
    // slot (a fading alpha), no pop.
    let gate = clamp((rain - f32(slot) / slots) * slots, 0.0, 1.0);
    if (gate <= 0.002) {
        return no_drop();
    }
    let key = slot + layer * 0x9E3779u;
    let s = vec2<f32>(hash(key, 1u), hash(key, 2u));
    let vary = hash(key, 3u);
    let advect = frame.drift.xy * max(frame.cloud_deck.y, 1.0) * RAIN_ADVECT;
    let home_volume = volume_home(s, advect, centre, side, fade);
    let home = home_volume.xy;
    let hit = landing(home);
    if (hit.y < -900.0) {
        return no_drop();
    }
    let surface = hit.x;
    // The fall, physics (RENDER-09-08): gravity from the spawn speed to the terminal speed;
    // the cycle is the fall plus a rest, the fall covers its span exactly.
    let vt = RAIN_FALL * (0.85 + vary * 0.3);
    let v0 = RAIN_V0_SHARE * vt;
    let t_fall = fall_time(RAIN_SPAN, v0, RAIN_G, vt);
    let period = t_fall + SPLASH_LIFE;
    let tau = fract(hash(key, 5u) + t / period) * period;
    if (tau >= t_fall) {
        return no_drop();
    }
    let speed_now = min(v0 + RAIN_G * tau, vt);
    let y = surface + RAIN_SPAN - min(fall_distance(tau, v0, RAIN_G, vt), RAIN_SPAN);
    // The wind of this fall (sampled at its start, so the slant holds for the fall).
    let wind = rain_wind(home, t - tau);
    let speed = vec3<f32>(wind.x, -speed_now, wind.y);
    let dir = speed / max(length(speed), 0.001);
    let left = t_fall - tau;
    let at = vec3<f32>(home.x - wind.x * left, y, home.y - wind.y * left);
    let view = at - frame.eye.xyz;
    let dist = length(view);
    let sky_share = 1.0 - covered(home, surface);
    // The lens guard: the near layer's drops right at the eye would be screen-sized smears.
    let near = select(smoothstep(0.4, 1.6, dist), smoothstep(1.2, 3.5, dist), layer == 0u);
    // The streak stops at the surface it falls into (RND-05, ours): its lower tip hangs half its
    // length along the fall, so at the end of the fall the tail would reach under the ground or
    // the water. The length is cut to land the tip on the surface; the splash layer then plays
    // where the streak ends.
    let wanted = length(speed) * RAIN_EXPOSURE * (0.75 + hash(key, 4u) * 0.5) * select(1.0, 0.65, layer == 0u);
    let len = min(wanted, 2.0 * max(y - surface, 0.0) / max(-dir.y, 0.05));
    if (len <= 0.001) {
        return no_drop();
    }
    let width = max(dist * RAIN_WIDTH_PER_DIST, 0.008) * (0.8 + vary * 0.4);
    let corner = streak_corner(at, dir, len, width, q);
    var out = no_drop();
    if (corner.z < -1.0) {
        return out;
    }
    let lit = rain_colour(view / max(dist, 1e-3), dist);
    out.clip = vec4<f32>(corner.xy, clamp(corner.z, 0.0, 1.0), 1.0);
    out.colour = lit.rgb;
    out.alpha = strength * gate * home_volume.z * sky_share * near * corner.w * mix(0.3, 1.0, lit.w) * smoothstep(0.0, FOG_LAST, lit.w);
    out.effect = vec2<f32>(0.0, 0.0);
    out.edge = q;
    return out;
}

// One splash where a drop meets the ground or the water (round 48, RENDER-09-11): the layer
// scatters short-lived impacts over the ground around the focus, each at a new world point per
// cycle (world-anchored like the drops), as many as the rain asks for. Instance `kind` 0 is the
// flat ring (bright on water, a dark damp ring on the ground), 1 the crown of droplets.
fn splash_drop(i: u32, q: vec2<f32>) -> Drop {
    let t = frame.eye.w;
    let rain = frame.weather.x;
    let index = i - SPLASH_BASE;
    let slot = index / 2u;
    let kind = index % 2u;
    let gate = clamp((rain - f32(slot) / f32(SPLASH_SLOTS)) * f32(SPLASH_SLOTS), 0.0, 1.0);
    if (gate <= 0.002) {
        return no_drop();
    }
    let period = 0.45 + hash(slot, 61u) * 0.35;
    let phase_all = t / period + hash(slot, 62u);
    let cycle = floor(phase_all);
    let life = phase_all - cycle;
    // The impact plays the first 45 % of the cycle.
    let phase = life / 0.45;
    if (phase >= 1.0) {
        return no_drop();
    }
    let k = u32(i32(cycle) & 0xFFFFF);
    let s = vec2<f32>(hash(slot * 7919u + k, 63u), hash(slot * 104729u + k, 64u));
    let focus = frame.eye.xyz + frame.cam_forward.xyz * frame.cam_forward.w;
    let home_volume = volume_home(s, vec2<f32>(0.0), focus.xz, SPLASH_SIDE, 0.25);
    let home = home_volume.xy;
    let hit = landing(home);
    if (hit.y < -900.0) {
        return no_drop();
    }
    let surface = hit.x;
    let is_water = hit.z > 0.5;
    let sky_share = 1.0 - covered(home, surface);
    let base = vec3<f32>(home.x, surface, home.y);
    let view = base - frame.eye.xyz;
    let dist = length(view);
    let lit = rain_colour(view / max(dist, 1e-3), dist);
    var out = no_drop();
    out.edge = q;
    let fade = gate * home_volume.z * sky_share * smoothstep(0.6, 2.0, dist) * lit.w;
    if (kind == 0u) {
        let radius = select(0.05 + 0.32 * phase, 0.06 + 0.5 * phase, is_water);
        let pos = vec3<f32>(base.x + q.x * 2.0 * radius, surface + 0.03, base.z + q.y * 2.0 * radius);
        out.clip = frame.view_proj * vec4<f32>(pos, 1.0);
        out.colour = select(lit.rgb * 0.55, lit.rgb * 1.2, is_water);
        out.alpha = select(0.28, 0.6, is_water) * (1.0 - phase) * (1.0 - phase) * fade;
        out.effect = vec2<f32>(select(2.0, 1.0, is_water), phase);
        out.corner = q * 2.0;
        return out;
    }
    // The crown: a billboard standing on the impact (the camera's right, the world's up).
    let w = select(0.34, 0.26, is_water);
    let h = select(0.26, 0.2, is_water);
    let right = normalize(vec3<f32>(frame.cam_right.x, 0.0, frame.cam_right.z) + vec3<f32>(1e-4, 0.0, 0.0));
    let pos = base + right * q.x * w + vec3<f32>(0.0, (q.y + 0.5) * h + 0.01, 0.0);
    out.clip = frame.view_proj * vec4<f32>(pos, 1.0);
    out.colour = lit.rgb * 1.25;
    out.alpha = 0.75 * (1.0 - phase * phase) * fade;
    out.effect = vec2<f32>(4.0, phase);
    out.corner = q;
    return out;
}

// A snow flake (RENDER-09-01): its scatter point in the volume, falling its own slow share,
// moving horizontally with the wind's share of the resolved speed, swaying and tumbling; it
// lands on the terrain's own height and fades in the last stretch of its fall (the settled
// cover is the ground's map).
fn snow_drop(i: u32, q: vec2<f32>) -> Drop {
    let t = frame.eye.w;
    let slot = i - SNOW_BASE;
    let n = f32(slot);
    let snow = frame.weather.y;
    let gate = clamp((snow - n / f32(SNOW_SLOTS)) * f32(SNOW_SLOTS), 0.0, 1.0);
    let base_alpha = gate * 0.92;
    if (base_alpha <= 0.002) {
        return no_drop();
    }
    let s = vec2<f32>(hash(slot, 1u), hash(slot, 2u));
    let vary = hash(slot, 3u);
    let centre = frame.eye.xyz + frame.cam_forward.xyz * frame.cam_forward.w;
    let wind = frame.wind.xy * frame.wind.w;
    let advect = frame.drift.xy * max(frame.cloud_deck.y, 1.0) * SNOW_ADVECT;
    let home_volume = volume_home(s, advect, centre.xz, VOLUME_SIDE, VOLUME_FADE);
    let home = home_volume.xy;
    let edge = home_volume.z;
    let hit = landing(home);
    if (hit.y < -900.0) {
        return no_drop();
    }
    let surface = hit.x;
    let fall = SNOW_FALL * (0.6 + vary * 0.8);
    let carry = 0.35 + hash(slot, 4u) * 0.4;
    let f = fract(hash(slot, 5u) + t * fall / SNOW_SPAN);
    let settle = smoothstep(0.0, 0.08, 1.0 - f);
    let sway = 0.7 * (1.0 + frame.wind_gust.x);
    let above = SNOW_SPAN * (1.0 - f);
    let pos = vec3<f32>(
        home.x - wind.x * carry * (1.0 - f) * SNOW_SPAN / fall
            + sin(t * 0.9 + n * 1.7) * sway,
        surface + above,
        home.y - wind.y * carry * (1.0 - f) * SNOW_SPAN / fall
            + cos(t * 0.7 + n * 2.3) * sway,
    );
    // The tumble: a spinning, squashed square reads as a flake turning in the air.
    let flake_size = (0.12 + vary * 0.14) * (1.0 + 0.15 * sin(t * 2.1 + n));
    let a = t * (1.0 + vary * 1.8) + n * 6.2831853;
    let squash = 0.75 + 0.25 * cos(a * 0.63);
    let side = flake_size * 0.5;
    let corner = vec2<f32>(q.x * 2.0 * side * squash, q.y * 2.0 * side);
    let ca = cos(a);
    let sa = sin(a);
    let rot = vec2<f32>(corner.x * ca - corner.y * sa, corner.x * sa + corner.y * ca);
    let world = pos + frame.cam_right.xyz * rot.x + frame.cam_up.xyz * rot.y;
    let dist = length(world - frame.eye.xyz);
    // The open sky's share over the landing cell (1 in the open, 0 under a roof).
    let sky_share = 1.0 - covered(home, surface);
    var out = no_drop();
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.colour = vec3<f32>(0.93, 0.95, 0.99);
    out.alpha = base_alpha * edge * settle * sky_share
        * smoothstep(0.4, 1.6, dist) * drop_fog(dist);
    out.effect = vec2<f32>(3.0, 0.0);
    out.edge = q;
    return out;
}

@vertex
fn vs_drop(@builtin(vertex_index) vertex: u32, @builtin(instance_index) i: u32) -> Drop {
    // The quad's corners, two triangles.
    let quad = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let c = quad[vertex];
    let q = vec2<f32>(c.x - 0.5, c.y - 0.5);
    if (i >= SNOW_BASE) {
        return snow_drop(i, q);
    }
    if (i >= SPLASH_BASE) {
        return splash_drop(i, q);
    }
    return rain_drop(i, q);
}

@fragment
fn fs_drop(drop: Drop) -> @location(0) vec4<f32> {
    if (drop.alpha <= 0.002) {
        discard;
    }
    var alpha = drop.alpha;
    let mode = drop.effect.x;
    if (abs(mode - 1.0) < 0.5) {
        // The water ring: a thin bright donut with a faint inner ring.
        let r = length(drop.corner);
        let ring = smoothstep(0.78, 0.9, r) * smoothstep(1.0, 0.9, r);
        let inner = smoothstep(0.45, 0.52, r) * smoothstep(0.6, 0.52, r) * 0.5;
        alpha = alpha * (ring + inner);
    } else if (abs(mode - 2.0) < 0.5) {
        // The ground's damp ring: a soft disc with a darker edge.
        let r = length(drop.corner);
        alpha = alpha * smoothstep(1.0, 0.6, r) * (0.4 + 0.6 * smoothstep(0.2, 0.8, r));
    } else if (abs(mode - 3.0) < 0.5) {
        // The flake: a soft disc with a six-armed hint as it turns.
        let r = length(drop.edge);
        let arms = 0.78 + 0.22 * cos(6.0 * atan2(drop.edge.y, drop.edge.x));
        alpha = alpha * smoothstep(0.5, 0.16, r) * arms;
    } else if (abs(mode - 4.0) < 0.5) {
        // The crown: five droplets thrown up and out on arcs, a sheet at the foot early on.
        let p = drop.effect.y;
        let uv = vec2<f32>(drop.corner.x + 0.5, drop.corner.y + 0.5);
        var a = 0.0;
        for (var k = 0; k < 5; k = k + 1) {
            let fk = f32(k);
            let spread = (fk - 2.0) * 0.19;
            let rise = 0.85 - abs(fk - 2.0) * 0.18;
            let x = 0.5 + spread * p * 1.6;
            let y = 0.08 + (rise * p * 2.0 - 1.9 * p * p) * 0.9;
            let d = length((uv - vec2<f32>(x, y)) * vec2<f32>(1.0, 1.3));
            a = max(a, smoothstep(0.075, 0.03, d));
        }
        let sheet = smoothstep(0.32, 0.0, abs(uv.x - 0.5)) * smoothstep(0.22, 0.0, uv.y) * (1.0 - p) * 0.6;
        alpha = alpha * max(a, sheet);
    } else {
        // The streak: a soft core across, tapering at the tail, brightest towards the tip.
        let across = abs(drop.edge.x) * 2.0;
        let s = drop.edge.y + 0.5;
        let core = (1.0 - across * across);
        alpha = alpha * core * core * pow(clamp(s, 0.0, 1.0), 0.6) * smoothstep(1.0, 0.82, s);
    }
    if (alpha <= 0.002) {
        discard;
    }
    return vec4<f32>(drop.colour, alpha);
}
"#;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const ADVECT: [f32; 2] = [0.0, 0.0];

    /// The drops take the fog in the encoding the land's shaders take it in; a second gamma would
    /// put bright specks on land the fog has already hidden.
    #[test]
    fn the_rain_is_fogged_in_the_lands_encoding() {
        let line = format!("const FOG_GAMMA: f32 = {:?};", crate::math::DISPLAY_GAMMA);
        assert!(PRECIP_WGSL.contains(&line), "{line}");
    }

    /// RND-05: a rain streak stops at the surface it falls into - its lower tip never hangs
    /// under the ground or the water - and the WGSL carries the same cut before it builds the
    /// quad (the pass is depth-tested against the scene, so a hill hides the drops behind it).
    #[test]
    fn a_streak_stops_at_the_surface_it_lands_on() {
        // A drop whose centre is 0.5 over the surface, falling straight down: the tail may hang
        // 0.5 under the centre, so a 2-unit streak is cut to 1.
        assert!((streak_len_at_surface(2.0, 0.5, 1.0) - 1.0).abs() < 1e-6);
        // In the air the wanted length is kept; at the surface no streak is left.
        assert_eq!(streak_len_at_surface(0.5, 10.0, 1.0), 0.5);
        assert_eq!(streak_len_at_surface(1.0, 0.0, 1.0), 0.0);
        // A slanted fall's tip hangs less: the cut is longer.
        assert!((streak_len_at_surface(4.0, 0.5, 0.5) - 2.0).abs() < 1e-6);
        let wgsl = precip_source();
        assert!(
            wgsl.contains(
                "let len = min(wanted, 2.0 * max(y - surface, 0.0) / max(-dir.y, 0.05));"
            ),
            "the shader's streak stops at its landing surface"
        );
        assert!(wgsl.contains("if (len <= 0.001) {"));
    }

    /// The wrap keeps a drop at its world position while the camera moves (RENDER-09-01's
    /// contract): as the focus pans in small steps, a drop's world point never changes except
    /// by a wrap, and a wrap happens only where the boundary fade has already taken the drop's
    /// alpha to zero - a pan never moves or pops a drop the player can see.
    #[test]
    fn a_drop_stands_while_the_camera_pans() {
        for k in 0..256u32 {
            let s = [
                (k as f32 * 0.618_034).fract(),
                (k as f32 * 0.414_214).fract(),
            ];
            let mut prev = volume_home(s, ADVECT, [0.0, 0.0]);
            let mut wraps = 0;
            for step in 1..=800 {
                let shift = step as f32 * 0.5;
                let now = volume_home(s, ADVECT, [shift, shift * 0.3]);
                let moved =
                    ((now.0[0] - prev.0[0]).powi(2) + (now.0[1] - prev.0[1]).powi(2)).sqrt();
                if moved > 1e-3 {
                    wraps += 1;
                    assert!(
                        prev.1 < 0.01 && now.1 < 0.01,
                        "slot {k} moved {moved} at fade {} -> {}",
                        prev.1,
                        now.1
                    );
                    assert!(
                        (moved - VOLUME_SIDE).abs() < 1.0,
                        "a wrap is one box side: {moved}"
                    );
                }
                prev = now;
            }
            // 400 units of pan cross the 120-unit box at least twice.
            assert!(wraps >= 2, "slot {k} wrapped {wraps} times");
        }
    }

    /// The wind's drift moves the whole field slowly, wrapped: the drops' world positions
    /// crawl with the weather, never jump.
    #[test]
    fn the_field_advects_without_jumps() {
        let s = [0.31, 0.62];
        let mut prev = volume_home(s, ADVECT, [0.0, 0.0]).0;
        let mut advect = [0.0f32, 0.0];
        for step in 1..=200 {
            advect[0] += 0.01;
            advect[1] += 0.004;
            let now = volume_home(s, advect, [0.0, 0.0]).0;
            let moved = ((now[0] - prev[0]).powi(2) + (now[1] - prev[1]).powi(2)).sqrt();
            assert!(moved < 1.0, "step {step} jumped {moved}");
            prev = now;
        }
    }

    /// The fall's closed form (RENDER-09-08): the drop lands exactly when the splash begins
    /// (the fall covers its span by `fall_time`), the speed never passes the terminal speed,
    /// and the fall accelerates (the distance's share grows). The round-45 rain cut its
    /// streaks a splash-share of the span above the ground and played the ring in the gap —
    /// the owner's "it ends 5-10 m above the ground".
    #[test]
    fn the_fall_lands_where_the_splash_begins() {
        for k in 0..64u32 {
            let vary = k as f32 / 64.0;
            let vt = RAIN_FALL * (0.85 + vary * 0.3);
            let v0 = RAIN_V0_SHARE * vt;
            let t_fall = fall_time(RAIN_SPAN, v0, RAIN_G, vt);
            // The fall covers its span exactly by its end.
            let landed = fall_distance(t_fall, v0, RAIN_G, vt);
            assert!(
                (landed - RAIN_SPAN).abs() < 1e-3,
                "vary {vary}: fell {landed} of {RAIN_SPAN}"
            );
            // The speed grows and never passes the terminal speed.
            let mut prev = 0.0;
            for step in 1..=32 {
                let tau = t_fall * step as f32 / 32.0;
                let d = fall_distance(tau, v0, RAIN_G, vt);
                let speed = (d - prev) / (t_fall / 32.0);
                assert!(
                    speed <= vt * 1.02 + 1e-3,
                    "vary {vary}: speed {speed} > {vt}"
                );
                assert!(speed + 1e-3 >= prev * 0.5, "vary {vary}: the fall slowed");
                prev = d;
            }
        }
    }

    /// The drop's screen motion in a low RPG camera is mostly downward (the owner's live
    /// review: "the rain does not FALL in the RPG perspective, it moves SIDEWAYS"): the
    /// drop's world path is the fall plus the wind's lean, and projected through a low
    /// third-person camera the screen motion must run down the view at every pitch, not
    /// across it. Mirrors the shader's own velocity build (the storm's wind, the fall's
    /// terminal speed) and projects two points of the path 50 ms apart.
    #[test]
    fn the_drop_falls_down_the_screen_in_the_rpg_camera() {
        // The storm's wind: the direction (x, z) and the speed 12 (weather.rs's storm row);
        // the shader's share (0.55..0.85) times the speed, the fall's terminal speed 38.
        for pitch_deg in [8.0f32, 14.0, 22.0] {
            let dir = [0.8f32, 0.6f32]; // the wind's direction, normalized
            let sheared = 12.0 * 0.7;
            let speed = [dir[0] * sheared, -RAIN_FALL, dir[1] * sheared];
            // The drop 6 u ahead, 3 u above its landing (mid-fall); the RPG camera 3 u up
            // looking at the ground ahead at the pitch.
            let pitch = pitch_deg.to_radians();
            let eye = crate::math::Vec3::new(0.0, 3.0, 0.0);
            let ahead = 6.0f32;
            let target = crate::math::Vec3::new(0.0, 3.0 - ahead * pitch.tan(), -ahead);
            let view_proj = crate::math::Mat4::perspective_lh(1.05, 16.0 / 9.0, 0.1, 500.0)
                * crate::math::Mat4::look_at(eye, target, crate::math::Vec3::new(0.0, 1.0, 0.0));
            let project = |p: [f32; 3]| {
                let [x, y, _, w] = view_proj.transform_point4(crate::math::Vec3::from_array(p));
                [x / w, y / w]
            };
            let dt = 0.05f32;
            let drop = [-2.0f32, 3.0, -12.0];
            let moved = [
                drop[0] + speed[0] * dt,
                drop[1] + speed[1] * dt,
                drop[2] + speed[2] * dt,
            ];
            let a = project(drop);
            let b = project(moved);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            // The screen motion runs down (the NDC's y falls) far more than it travels
            // across: the fall's share is the wind's lean times at least two.
            assert!(
                dy.abs() > dx.abs() * 2.0,
                "pitch {pitch_deg}: screen motion ({dx:.3}, {dy:.3}) not mostly downward"
            );
            assert!(dy < 0.0, "pitch {pitch_deg}: the drop rose on screen");
        }
    }

    /// The density gates the instance count: nothing draws without rain or snow, everything
    /// with either (the shader shades the slots in).
    #[test]
    fn the_pass_draws_only_when_the_weather_shows() {
        let count = |ranges: Vec<std::ops::Range<u32>>| -> u32 {
            ranges.iter().map(|r| r.end - r.start).sum()
        };
        let mut mix =
            Mix::drought(crate::weather::Profile::of(crate::weather::WeatherKind::Clear).mix());
        assert!(draw_ranges(&mix, RainQuality::High).is_empty());
        mix.rain = 0.75;
        // Rain: every layer and the splashes (two instances each), no snow.
        assert_eq!(
            count(draw_ranges(&mix, RainQuality::High)),
            RAIN_NEAR_SLOTS + RAIN_SLOTS + RAIN_FAR_SLOTS + SPLASH_SLOTS * 2
        );
        // Low: no near layer, half the rest; Off: nothing of the rain.
        assert_eq!(
            count(draw_ranges(&mix, RainQuality::Low)),
            (RAIN_SLOTS + RAIN_FAR_SLOTS) / 2 + SPLASH_SLOTS
        );
        assert!(draw_ranges(&mix, RainQuality::Off).is_empty());
        mix.rain = 0.0;
        mix.snow = 0.4;
        assert_eq!(
            draw_ranges(&mix, RainQuality::High),
            vec![SNOW_BASE..SNOW_BASE + SNOW_SLOTS]
        );
    }

    /// The instance layout (round 48): the layers sit back to back in the shader's order and
    /// the WGSL's bases agree with the Rust ones, so no slot is drawn as the wrong kind.
    #[test]
    fn the_layers_sit_back_to_back() {
        assert_eq!(MID_BASE, RAIN_NEAR_SLOTS);
        assert_eq!(FAR_BASE, MID_BASE + RAIN_SLOTS);
        assert_eq!(SPLASH_BASE, FAR_BASE + RAIN_FAR_SLOTS);
        assert_eq!(SNOW_BASE, SPLASH_BASE + 2 * SPLASH_SLOTS);
        for (name, value) in [
            ("RAIN_NEAR_SLOTS", RAIN_NEAR_SLOTS),
            ("RAIN_SLOTS", RAIN_SLOTS),
            ("RAIN_FAR_SLOTS", RAIN_FAR_SLOTS),
            ("SPLASH_SLOTS", SPLASH_SLOTS),
            ("SNOW_SLOTS", SNOW_SLOTS),
            ("MID_BASE", MID_BASE),
            ("FAR_BASE", FAR_BASE),
            ("SPLASH_BASE", SPLASH_BASE),
            ("SNOW_BASE", SNOW_BASE),
        ] {
            let line = format!("const {name}: u32 = {value};");
            assert!(PRECIP_WGSL.contains(&line), "the WGSL lacks `{line}`");
        }
        // Every falling streak gets a real corner: the round-46 merge left the streak's clip
        // unassigned, so no drop drew (the owner's "the rain is really bad").
        assert!(PRECIP_WGSL.contains("out.clip = vec4<f32>(corner.xy"));
        // The slant reads the shared gust field once per fall.
        assert!(PRECIP_WGSL.contains("let wind = rain_wind(home, t - tau);"));
        assert!(precip_source().contains("fn wind_gust_at("));
    }

    /// The WGSL keeps the pass constants and the world-anchored rule (the Rust tests read the
    /// mirror; this pins the shader's own copies).
    #[test]
    fn the_wgsl_keeps_the_pass_constants() {
        assert!(PRECIP_WGSL.contains("const RAIN_SLOTS: u32 = 8192;"));
        assert!(PRECIP_WGSL.contains("const SNOW_SLOTS: u32 = 4096;"));
        assert!(PRECIP_WGSL.contains("const VOLUME_SIDE: f32 = 120.0;"));
        assert!(PRECIP_WGSL.contains("fn wrap_centred"));
        assert!(PRECIP_WGSL.contains("fn volume_home"));
        assert!(PRECIP_WGSL.contains("fn covered"));
        assert!(PRECIP_WGSL.contains("textureDimensions(field)"));
        // RENDER-09-07: the terrain's own heights decide where a fall ends, and RENDER-09-08's
        // closed form carries the fall there (the streaks run all the way down to the ground).
        assert!(PRECIP_WGSL.contains("fn terrain_height"));
        assert!(PRECIP_WGSL.contains("fn landing"));
        assert!(PRECIP_WGSL.contains("fn fall_distance"));
        assert!(PRECIP_WGSL.contains("fn fall_time"));
        assert!(PRECIP_WGSL.contains("const RAIN_G: f32 = 60.0;"));
        assert!(PRECIP_WGSL.contains("var ground: texture_2d<f32>;"));
        assert_eq!(PRECIP_WGSL.matches("let hit = landing(home);").count(), 3);
        // No screen-space anchoring: the volume reads the focus, never the eye's own x/z.
        assert!(!PRECIP_WGSL.contains("frame.eye.x + (r.x"));
        // The cover map is read, and a covered column falls nothing (it once drew only there).
        assert_eq!(
            PRECIP_WGSL.matches("1.0 - covered(home, surface)").count(),
            3
        );
        assert!(PRECIP_WGSL.contains("var cover: texture_2d<f32>;"));
    }

    /// The frame copy mirrors the uniform row for row up to `weather` (the rows are
    /// positional; a short copy reads every later row shifted).
    #[test]
    fn the_precip_frame_mirrors_the_uniform_row_for_row() {
        use crate::shafts::tests::frame_rows;
        let main = frame_rows(crate::shaders::COMMON_WGSL);
        let mine = frame_rows(PRECIP_WGSL);
        assert_eq!(mine.last().map(String::as_str), Some("weather"));
        assert_eq!(
            mine,
            main.get(..mine.len())
                .map(<[String]>::to_vec)
                .unwrap_or_default()
        );
    }

    /// The ground map carries the terrain's own heights in world units (RENDER-09-07); a map
    /// without a height field reads as "no terrain".
    #[test]
    fn the_ground_map_carries_the_terrain_heights() {
        let heights: Vec<u16> = vec![0, 100, 200, 400];
        let world = ground_heights(2, &heights, crate::terrain::TerrainScale::ENGINE).unwrap();
        assert_eq!(world.len(), 4);
        assert!(
            (world[3] - 400.0 * crate::terrain::TerrainScale::ENGINE.height_scale).abs() < 1e-4
        );
        assert!(ground_heights(0, &[], crate::terrain::TerrainScale::ENGINE).is_none());
        assert!(ground_heights(2, &[], crate::terrain::TerrainScale::ENGINE).is_none());
    }

    /// The half encoder round-trips the cover's heights within f16's precision.
    #[test]
    fn the_half_encoder_round_trips() {
        for v in [-1000.0, 0.0, 6.5, 18.25, 300.0] {
            let back = f16_to_f32(half(v));
            assert!((back - v).abs() < 0.6, "{v} -> {back}");
        }
        assert_eq!(half(f32::NAN), 0, "a NaN poisons nothing");
    }

    /// Decode binary16 back (the test's own window; the GPU does the real decoding).
    fn f16_to_f32(bits: u16) -> f32 {
        let sign = if bits & 0x8000 != 0 { -1.0f32 } else { 1.0 };
        let e = ((bits >> 10) & 0x1f) as i32;
        let m = bits & 0x03ff;
        let magnitude = if e == 0 {
            f32::from(m) * (2.0f32).powi(-24)
        } else {
            (f32::from(m) / 1024.0 + 1.0) * (2.0f32).powi(e - 15)
        };
        sign * magnitude
    }
}
