// SPDX-License-Identifier: GPL-3.0-or-later
//! The sky cube and the water's GPU side (RENDER-01-11/13/14).
//!
//! * **The sky cube.** The sky shader (`crate::shaders`, `SKY_WGSL`) draws the dome, the cloud
//!   layer and the horizon fog for any view; the camera's view is one, the six faces of a small
//!   cube texture ([`SKY_CUBE_SIZE`], [`SKY_CUBE_MIPS`] levels, each level drawn directly) are
//!   the others. The cube is redrawn when the light changes or [`SKY_CUBE_INTERVAL`] seconds have
//!   passed (the clouds drift), and the water and the reflective materials sample it.
//! * **The water.** Its constants live here; its simulation and pipelines are
//!   [`crate::fluid`] (RENDER-01-15).
//!
//! All of it is ours where RENDER-01-13 does not say otherwise: the original's water shader is
//! not decoded, only its inputs.

use crate::error::R;
use crate::lighting::SceneLight;
use crate::math::Vec3;
use crate::scene::{Scene, TextureData};
use crate::water::WaterLayer;
use std::num::NonZeroU64;
use std::sync::Mutex;

/// The sky cube's face size in texels (ours).
pub const SKY_CUBE_SIZE: u32 = 128;
/// The sky cube's mip levels, each drawn by the sky shader at its own size (ours).
pub const SKY_CUBE_MIPS: u32 = 4;
/// How often the sky cube is redrawn for the drifting clouds, seconds (ours).
pub const SKY_CUBE_INTERVAL: f32 = 0.1;
/// The sky cube's format: linear colour.
pub const SKY_CUBE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The stride of the sky views' uniform entries (the dynamic offset alignment).
const VIEW_STRIDE: u64 = 256;
/// The sky views: the camera's, the cube's six faces, then the water's mirror camera (ours,
/// RENDER-01-23).
const VIEWS: u64 = 8;
/// The entry the planar reflection's sky view is written to.
const REFLECTION_VIEW: u64 = 7;

/// The cloud layer's tiling, direction (turns) and speed (`WeatherCloudLayer("sky_layer_cirrus.
/// msh", 1.2, 0.25, 0.2)`, read as `SetLayer`'s `(scale, direction, speed)`; ours: what the
/// engine does with the three values, stored at the weather record's `+0xC`, `+4` and `+0`
/// (0x00879390), is not read).
pub const CLOUD_LAYER: WaterLayer = WaterLayer {
    scale: 1.2,
    direction: 0.25,
    speed: 0.2,
};
/// The cloud deck's settings (ours, vis-r26): how much of the sky it covers, how wide one cloud
/// is, and the direction and speed it drifts at. Behind the scenes (no UI); the default gives
/// about one cloud every 30 s covering 5-10 % of the sky, moving with the one wind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CloudDeck {
    /// How much of the sky the deck covers, per cent (5..=10 by default).
    pub coverage: f32,
    /// How wide one cloud is, in world units.
    pub size: f32,
    /// The direction it drifts towards, in turns (0..1).
    pub direction: f32,
    /// Its speed, in world units per second.
    pub speed: f32,
}

impl CloudDeck {
    /// The default deck: sparse, drifting with the one wind.
    pub fn default_deck() -> Self {
        let w = wind();
        CloudDeck {
            coverage: 8.0,
            size: CLOUD_FEATURE,
            direction: CLOUD_LAYER.direction,
            speed: w.speed,
        }
    }

    /// The deck's coverage as a fraction (0..=1).
    pub fn coverage_fraction(self) -> f32 {
        (self.coverage / 100.0).clamp(0.0, 1.0)
    }

    /// The noise threshold that gives roughly `coverage` of the sky.
    pub fn threshold(self) -> f32 {
        (0.86 - self.coverage_fraction()).clamp(0.7, 0.85)
    }
}

/// The one wind of the map (RENDER-01-27): its direction and speed are the weather's cloud layer's
/// (the data's `WeatherCloudLayer("sky_layer_cirrus.msh", 1.2, 0.25, 0.2)`); the water's swell and
/// drift, the clouds' drift and the foliage's sway read this one value, so they agree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wind {
    /// The direction it blows towards, renderer space `(x, z)`, unit length.
    pub direction: [f32; 2],
    /// Its speed, world units per second (ours: `4 + 10 x speed`, so weather 0's speed 0.2
    /// gives a light 6).
    pub speed: f32,
}

impl Wind {
    /// The wind of a cloud layer: it blows the way the layer drifts (`2 pi direction`).
    pub fn from_cloud_layer(layer: WaterLayer) -> Wind {
        let angle = layer.direction * std::f32::consts::TAU;
        Wind {
            direction: [angle.cos(), angle.sin()],
            speed: 4.0 + 10.0 * layer.speed,
        }
    }

    /// The gust strength the sway reads, `0..=1` (ours; RENDER-03-12's mass model rides it):
    /// the shipped weather's 6 units/s is a light breeze (a third of a gust — the crown
    /// responds, it does not lean), the storm kinds' 14+ reach the full gust. The model's own
    /// amplitude falls with the species' mass. Calm default: the owner's "trees wobble like
    /// grass" was the old `speed / 6` curve, which made the shipped 6 u/s a full gust.
    pub fn sway_strength(self) -> f32 {
        ((self.speed - 2.0) / 12.0).clamp(0.0, 1.0)
    }
}

/// One species' wind motion (RENDER-03-12, **ours**): the mass model's table. The sway is a
/// damped inverted pendulum — the crown (mass) leaning on the trunk (stiffness) swings with
/// the period `2pi sqrt(mass/stiffness)`: big trees move little and slowly, blades move much
/// and fast; the trunk itself stiff and the crown bends above a hinge; leaves flutter at a
/// quick period on top, and a leafless crown does not flutter at all. The classes follow the
/// model's reasoning (larger mass, smaller and slower), not the engine's data: the engine
/// carries no wind rule (RENDER-01-27).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwingSpecies {
    /// Where the crown's hinge stands as a share of the plant's height (`0`: the whole blade
    /// bends, grasses and reeds; `0.6`: the trunk holds its lower two thirds, trees).
    pub hinge: f32,
    /// The trunk's sway period, seconds: a mass on a stiff trunk is slow; big trees period
    /// 4-10 s, blades 1-2.
    pub period: f32,
    /// The crown's excursion at a full gust, world units at the plant's top. The mass holds
    /// big crowns down: a beech reaches 0.3, a blade 0.6.
    pub amplitude: f32,
    /// The leaf flutter's share of the motion (`0`: a leafless crown — bare trees do not
    /// flutter; needles 0.2; meadow leaves 0.7).
    pub flutter: f32,
    /// The flutter's own period, seconds (quick).
    pub flutter_period: f32,
}

/// The species the map's plants fall into (ours), by name keywords as `foliage_sway` names
/// them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SwingKind {
    #[default]
    None,
    /// The big crowns: oak, beech, elm, maple, poplar, birch — the heaviest mass, slow, and
    /// little flutter against the branches.
    Broadleaf,
    /// The conifers: pine, fir, spruce. Needles do not flutter; the crown sway carries them.
    Conifer,
    /// The leafless: dead and withered trees — the faintest branch sway only, no flutter.
    Leafless,
    /// The blades and shrubs: reeds, ferns, flowers, grasses, bushes — the quick, big movers.
    Small,
}

impl SwingKind {
    /// The species' numbers (ours, from the model's reasoning in [`SwingSpecies`]).
    pub fn numbers(self) -> SwingSpecies {
        match self {
            SwingKind::Broadleaf => SwingSpecies {
                hinge: 0.55,
                period: 6.5,
                amplitude: 0.22,
                flutter: 0.55,
                flutter_period: 0.7,
            },
            SwingKind::Conifer => SwingSpecies {
                hinge: 0.6,
                period: 4.5,
                amplitude: 0.3,
                flutter: 0.2,
                flutter_period: 0.9,
            },
            SwingKind::Leafless => SwingSpecies {
                hinge: 0.5,
                period: 5.2,
                amplitude: 0.18,
                flutter: 0.0,
                flutter_period: 1.0,
            },
            SwingKind::Small => SwingSpecies {
                hinge: 0.0,
                period: 1.8,
                amplitude: 0.55,
                flutter: 0.7,
                flutter_period: 0.5,
            },
            SwingKind::None => SwingSpecies {
                hinge: 0.0,
                period: 1.0,
                amplitude: 0.0,
                flutter: 0.0,
                flutter_period: 0.5,
            },
        }
    }
}

impl SwingKind {
    /// The species the plant's own names say: `foliage_sway` names a plant; the species asks
    /// what kind it is. The bare words win over the leaf words (a dead bush does not flutter).
    pub fn of_name(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        if [
            "dead", "leafless", "wither", "dried", "bare", "stub", "stump", "log", "bald",
            "burned", "burnt", "chopped", "treecut",
        ]
        .into_iter()
        .any(|w| lower.contains(w))
        {
            SwingKind::Leafless
        } else if ["oak", "beech", "elm", "maple", "poplar", "birch"]
            .into_iter()
            .any(|w| lower.contains(w))
        {
            SwingKind::Broadleaf
        } else if ["pine", "fir", "spruce", "conif", "cedar"]
            .into_iter()
            .any(|w| lower.contains(w))
        {
            SwingKind::Conifer
        } else if [
            "bush", "shrub", "reed", "fern", "flower", "grass", "herb", "wheat", "berry", "vine",
            "leaves", "plant", "foliage", "hedge", "lenya",
        ]
        .into_iter()
        .any(|w| lower.contains(w))
        {
            SwingKind::Small
        } else if lower.contains("tree") {
            // The plain `nature_tree_*` names: the honest default is a broadleaf's crown.
            SwingKind::Broadleaf
        } else {
            SwingKind::Small
        }
    }
}

/// The map's wind: the scenario's override when one stands (RENDER-04, `wind::set_wind_override`),
/// else the weather's cloud layer until the weather record itself is read. The water's spectrum
/// and the cloud deck read this one value.
pub fn wind() -> Wind {
    crate::wind::override_wind()
        .map(|over| over.wind)
        .unwrap_or_else(|| Wind::from_cloud_layer(CLOUD_LAYER))
}
/// The map's cloud deck: sparse by default, drifting with the one wind.
pub fn cloud_deck() -> CloudDeck {
    CloudDeck::default_deck()
}
/// How high the cloud deck's base stands above the map, in world units (ours, vis-l7): the
/// volume the sky marches and the deck the shadow is projected to (`shaders::COMMON_WGSL`'s
/// `CLOUD_ALTITUDE`, which the shader keeps as a literal).
pub const CLOUD_PLANE_HEIGHT: f32 = 140.0;
/// How deep the cloud deck is, in world units (ours, vis-l7; the shader's `CLOUD_THICKNESS`).
pub const CLOUD_THICKNESS: f32 = 45.0;
/// How wide one cloud is, in world units (ours, vis-l7; the shader's `CLOUD_FEATURE`). The old
/// flat layer's `CLOUD_REPEATS` at the old 60-unit plane gave the same 1/143 spacing, so the
/// shadow on the ground keeps the size the owner saw.
pub const CLOUD_FEATURE: f32 = 143.0;
/// How much of the sun a cloud takes away at full cover (ours: the same shade a tree gives,
/// RENDER-01-07's `SHADOW_STRENGTH`, so the picture stays in one light).
pub const CLOUD_SHADOW_STRENGTH: f32 = 0.5;
/// How strongly the cloud texture's cover counts as shade (its alpha averages 50/255, so this
/// makes a typical thin cloud take about a tenth of the sun and a dense one half).
pub const CLOUD_SHADOW_COVER: f32 = 1.4;
/// How many times the cloud layer's texture repeats over one unit of the sky's tangent
/// (`dir.xz / dir.y`), the old flat mapping's `CLOUD_REPEATS` (RENDER-01-11). The volume keeps
/// the same 143-unit cloud spacing on the deck (`CLOUD_FEATURE`), so the cirrus detail and the
/// ground shadow keep the scale the owner saw.
pub const CLOUD_REPEATS: f32 = 0.42;

/// The water's base reflectance at normal incidence (ours, calibrated: the open sea of the
/// Greyfell start at 09:10 reads about the original's `(138, 146, 200)`; physical water is
/// 0.02, which leaves the body colour alone from the standard camera's height).
pub const WATER_F0: f32 = 0.36;
/// How much of the fog colour the water's body takes on (ours, calibrated with [`WATER_F0`]:
/// the script colours alone, `(70, 80, 80)` and `(50, 60, 255)`, read far darker or far bluer
/// than the original's water; the air's colour is what lends it its lavender).
pub const WATER_HAZE: f32 = 0.25;
/// The historical normal-map tilt of RENDER-01-13, now a multiplier of the fluid water's
/// `DETAIL_STRENGTH` (ours, RENDER-01-23: 0.2 x 0.8 = 0.16, the owner's calm surface).
pub const RIPPLE_STRENGTH: f32 = 0.8;

/// The basis of cube face `face` (wgpu's order +X, -X, +Y, -Y, +Z, -Z): right, up and
/// forward such that the face's texel at normalised device `(x, y)` looks along
/// `forward + right * x + up * y`.
pub fn cube_face_basis(face: usize) -> (Vec3, Vec3, Vec3) {
    let v = Vec3::new;
    match face {
        0 => (v(0.0, 0.0, -1.0), v(0.0, 1.0, 0.0), v(1.0, 0.0, 0.0)),
        1 => (v(0.0, 0.0, 1.0), v(0.0, 1.0, 0.0), v(-1.0, 0.0, 0.0)),
        2 => (v(1.0, 0.0, 0.0), v(0.0, 0.0, -1.0), v(0.0, 1.0, 0.0)),
        3 => (v(1.0, 0.0, 0.0), v(0.0, 0.0, 1.0), v(0.0, -1.0, 0.0)),
        4 => (v(1.0, 0.0, 0.0), v(0.0, 1.0, 0.0), v(0.0, 0.0, 1.0)),
        _ => (v(-1.0, 0.0, 0.0), v(0.0, 1.0, 0.0), v(0.0, 0.0, -1.0)),
    }
}

/// One sky view as the shader's `SkyView`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SkyViewUniform {
    right: [f32; 4],
    up: [f32; 4],
    forward: [f32; 4],
}

/// The cloud layer's offset after `seconds`, in repeats.
pub fn cloud_drift(seconds: f32) -> [f32; 2] {
    // The deck drifts at its own speed along its own direction; one repeat is one cloud's width.
    let deck = cloud_deck();
    cloud_drift_of(deck, seconds)
}

/// [`cloud_drift`] of an explicit deck (the weather orchestrator's kind, RENDER-03).
pub fn cloud_drift_of(deck: CloudDeck, seconds: f32) -> [f32; 2] {
    let angle = deck.direction * std::f32::consts::TAU;
    let d = deck.speed * seconds / deck.size;
    // No wrap: the noise reads the offset whole, so a repeat crossing cannot pop the deck.
    [angle.cos() * d, angle.sin() * d]
}

fn uniform_entry(binding: u32, size: u64, dynamic: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: NonZeroU64::new(size),
        },
        count: None,
    }
}

fn texture_entry(
    binding: u32,
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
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

/// Upload a texture with its mip chain in a linear format (normal maps, the cloud layer's
/// alpha), or a 1x1 texel of `fallback` when there is none.
pub(crate) fn linear_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    texture: Option<&TextureData>,
    fallback: [u8; 4],
) -> wgpu::Texture {
    let usable = texture.filter(|t| {
        t.width > 0
            && t.height > 0
            && t.rgba8()
                .is_some_and(|px| px.len() == (t.width * t.height * 4) as usize)
    });
    let (width, height, base) = match usable {
        Some(t) => (t.width, t.height, t.rgba8().unwrap_or_default().to_vec()),
        None => (1, 1, fallback.to_vec()),
    };
    let mut levels = vec![(width, height, base)];
    levels.extend(crate::texprep::mip_chain(
        levels.first().map_or(&[][..], |l| &l.2),
        width,
        height,
    ));
    let gpu = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, (w, h, data)) in levels.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &gpu,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(*h),
            },
            wgpu::Extent3d {
                width: *w,
                height: *h,
                depth_or_array_layers: 1,
            },
        );
    }
    gpu
}

pub(crate) fn repeat_sampler(device: &wgpu::Device, label: &str) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(label),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: crate::gpu::ANISOTROPY,
        ..Default::default()
    })
}

/// The sky: the camera's sky pipeline, the cube and its pipeline, the views' uniforms.
pub struct SkyGpu {
    pub layout: wgpu::BindGroupLayout,
    pub bind_group: wgpu::BindGroup,
    views: wgpu::Buffer,
    cube_pipeline: wgpu::RenderPipeline,
    /// The cube as a whole (the shaders sample it) and one view per face and level.
    pub cube_view: wgpu::TextureView,
    pub cube_sampler: wgpu::Sampler,
    /// The cloud layer, which the sky draws and the world's light reads for its shadow.
    pub cloud_view: wgpu::TextureView,
    pub cloud_sampler: wgpu::Sampler,
    face_views: Vec<(usize, u32, wgpu::TextureView)>,
    /// The light and the time the cube was last drawn for.
    drawn: Mutex<Option<(SceneLight, f32)>>,
    _textures: Vec<wgpu::Texture>,
}

impl SkyGpu {
    /// Build the sky's resources: the bind group layout (the views' uniform, the cloud layer),
    /// the cube, its pipeline (`sky_shader`'s `vs_sky`/`fs_sky` into [`SKY_CUBE_FORMAT`]).
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame_bgl: &wgpu::BindGroupLayout,
        sky_shader: &wgpu::ShaderModule,
        scene: &Scene,
    ) -> R<SkyGpu> {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render sky view layout"),
            entries: &[
                uniform_entry(0, std::mem::size_of::<SkyViewUniform>() as u64, true),
                texture_entry(
                    1,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                sampler_entry(2),
                // The engine's own dome texture and star sprite (RENDER-02-09).
                texture_entry(
                    3,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                texture_entry(
                    4,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                // The original sky's art (lane classic-r39, C9): `sky_detail`, `sky_sun`,
                // `sky_moon` side by side (`water::classic_sky_atlas`).
                texture_entry(
                    5,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
            ],
        });
        let views = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render sky views"),
            size: VIEW_STRIDE * VIEWS,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        for face in 0..6 {
            let (right, up, forward) = cube_face_basis(face);
            // Stars only (mode 2): the cube carries the stars the water's reflection shows,
            // but not the sun disc - the water adds its own glint (RENDER-08-C6).
            let entry = SkyViewUniform {
                right: [right.x, right.y, right.z, 1.0],
                up: [up.x, up.y, up.z, 1.0],
                forward: [forward.x, forward.y, forward.z, 2.0],
            };
            queue.write_buffer(
                &views,
                VIEW_STRIDE * (face as u64 + 1),
                bytemuck::bytes_of(&entry),
            );
        }
        let clouds = linear_texture(
            device,
            queue,
            "sf-render cloud layer",
            scene.environment.as_ref().and_then(|e| e.clouds.as_ref()),
            [255, 255, 255, 0],
        );
        let cloud_view = clouds.create_view(&wgpu::TextureViewDescriptor::default());
        let cloud_sampler = repeat_sampler(device, "sf-render cloud sampler");
        // The engine's own dome texture and star sprite (RENDER-02-09); a white dome and an
        // invisible star when the install lacks them, so the sky still draws.
        let sky_layer = linear_texture(
            device,
            queue,
            "sf-render sky layer",
            scene
                .environment
                .as_ref()
                .and_then(|e| e.sky_layer.as_ref()),
            [255, 255, 255, 255],
        );
        let sky_layer_view = sky_layer.create_view(&wgpu::TextureViewDescriptor::default());
        let star = linear_texture(
            device,
            queue,
            "sf-render sky star",
            scene.environment.as_ref().and_then(|e| e.star.as_ref()),
            [255, 255, 255, 0],
        );
        let star_view = star.create_view(&wgpu::TextureViewDescriptor::default());
        let classic_sky = linear_texture(
            device,
            queue,
            "sf-render classic sky",
            scene
                .environment
                .as_ref()
                .and_then(|e| e.classic_sky.as_ref()),
            [217, 217, 217, 255],
        );
        let classic_sky_view = classic_sky.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render sky views"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &views,
                        offset: 0,
                        size: NonZeroU64::new(std::mem::size_of::<SkyViewUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&cloud_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&cloud_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&sky_layer_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&star_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&classic_sky_view),
                },
            ],
        });
        let cube = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render sky cube"),
            size: wgpu::Extent3d {
                width: SKY_CUBE_SIZE,
                height: SKY_CUBE_SIZE,
                depth_or_array_layers: 6,
            },
            mip_level_count: SKY_CUBE_MIPS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SKY_CUBE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let cube_view = cube.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        });
        let mut face_views = Vec::with_capacity(6 * SKY_CUBE_MIPS as usize);
        for face in 0..6usize {
            for level in 0..SKY_CUBE_MIPS {
                let view = cube.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("sf-render sky cube face"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    base_array_layer: face as u32,
                    array_layer_count: Some(1),
                    ..Default::default()
                });
                face_views.push((face, level, view));
            }
        }
        let cube_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render sky cube sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render sky cube pipeline layout"),
            bind_group_layouts: &[Some(frame_bgl), Some(&layout)],
            immediate_size: 0,
        });
        let cube_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render sky cube pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: sky_shader,
                entry_point: Some("vs_sky"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: sky_shader,
                entry_point: Some("fs_sky"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SKY_CUBE_FORMAT,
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
        Ok(SkyGpu {
            layout,
            bind_group,
            views,
            cube_pipeline,
            cube_view,
            cube_sampler,
            cloud_view,
            cloud_sampler,
            face_views,
            drawn: Mutex::new(None),
            _textures: vec![clouds, sky_layer, star, classic_sky, cube],
        })
    }

    /// Write the camera's sky view (entry 0): its basis and the tangents of its half angles.
    pub fn set_camera_view(
        &self,
        queue: &wgpu::Queue,
        right: Vec3,
        up: Vec3,
        forward: Vec3,
        tan_h: f32,
        tan_v: f32,
    ) {
        self.set_view(queue, 0, right, up, forward, tan_h, tan_v);
    }

    /// Write the water's mirror camera sky view (ours, RENDER-01-23): the basis reflected across
    /// the water plane, so the reflection pass draws the sky the mirrored eye sees.
    pub fn set_reflection_view(
        &self,
        queue: &wgpu::Queue,
        right: Vec3,
        up: Vec3,
        forward: Vec3,
        tan_h: f32,
        tan_v: f32,
    ) {
        self.set_view(queue, REFLECTION_VIEW, right, up, forward, tan_h, tan_v);
    }

    /// The dynamic offset of the mirror camera's sky view entry.
    pub fn reflection_offset(&self) -> u32 {
        (VIEW_STRIDE * REFLECTION_VIEW) as u32
    }

    #[allow(clippy::too_many_arguments)]
    fn set_view(
        &self,
        queue: &wgpu::Queue,
        view: u64,
        right: Vec3,
        up: Vec3,
        forward: Vec3,
        tan_h: f32,
        tan_v: f32,
    ) {
        let entry = SkyViewUniform {
            right: [right.x, right.y, right.z, tan_h],
            up: [up.x, up.y, up.z, tan_v],
            forward: [forward.x, forward.y, forward.z, 1.0],
        };
        queue.write_buffer(&self.views, VIEW_STRIDE * view, bytemuck::bytes_of(&entry));
    }

    /// Forget what the cube was drawn for: the next frame draws it again from its own light and
    /// cloud time. A warm runner's reset calls it, so the reset's first frame shows the sky its
    /// own hour and clouds make, exactly as a fresh process' first frame does
    /// (`docs/TESTING.md`, "Warm runner").
    pub fn forget_drawn(&self) {
        let mut drawn = self
            .drawn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *drawn = None;
    }

    /// Draw the cube's faces into `encoder` when the light changed or the clouds drifted
    /// [`SKY_CUBE_INTERVAL`]; returns whether it was drawn. The frame uniform must already hold
    /// this frame's sky.
    pub fn update_cube(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame_bind_group: &wgpu::BindGroup,
        light: &SceneLight,
        seconds: f32,
    ) -> bool {
        let mut drawn = self
            .drawn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let fresh = drawn
            .as_ref()
            .is_none_or(|(l, t)| l != light || (seconds - t).abs() >= SKY_CUBE_INTERVAL);
        if !fresh {
            return false;
        }
        *drawn = Some((*light, seconds));
        for (face, _, view) in &self.face_views {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render sky cube face"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(&self.cube_pipeline);
            pass.set_bind_group(0, frame_bind_group, &[]);
            pass.set_bind_group(
                1,
                &self.bind_group,
                &[(VIEW_STRIDE * (*face as u64 + 1)) as u32],
            );
            pass.draw(0..3, 0..1);
        }
        true
    }
}

/// What the water pipeline is built from (the renderer's shared pieces).
pub struct WaterPipelineParts<'a> {
    pub frame_bgl: &'a wgpu::BindGroupLayout,
    pub material_bgl: &'a wgpu::BindGroupLayout,
    /// The water's own material layout (RENDER-01-R28-matlook-1/2): the three entries its
    /// shader reads, without the scene materials' specular and normal maps, so its fragment
    /// stage stays under the downlevel 16-sampled-texture limit it was already near.
    pub water_material_bgl: &'a wgpu::BindGroupLayout,
    pub shadow_bgl: &'a wgpu::BindGroupLayout,
    pub buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    pub primitive: wgpu::PrimitiveState,
    pub multisample: wgpu::MultisampleState,
    pub target_format: wgpu::TextureFormat,
    /// Whether the water refracts the opaque pass (drawn whole, writing depth) or blends over
    /// it (no multisampling, so no resolved copy to sample).
    pub refraction: bool,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::expect_used)]
mod tests {
    use super::*;

    /// The faces follow the cube-map convention wgpu samples with: the major axis picks the
    /// face, and the face's texel coordinates `(s, t)` (t down) are D3D's.
    #[test]
    fn the_cube_faces_follow_the_sampling_convention() {
        for face in 0..6 {
            let (right, up, forward) = cube_face_basis(face);
            for (x, y) in [(0.5f32, 0.25f32), (-0.7, 0.6), (0.1, -0.9)] {
                let d = forward + right.scale(x) + up.scale(y);
                // The face and texel the convention gives for `d`.
                let (ax, ay, az) = (d.x.abs(), d.y.abs(), d.z.abs());
                let (f, sc, tc, ma) = if ax >= ay && ax >= az {
                    if d.x > 0.0 {
                        (0, -d.z, -d.y, ax)
                    } else {
                        (1, d.z, -d.y, ax)
                    }
                } else if ay >= az {
                    if d.y > 0.0 {
                        (2, d.x, d.z, ay)
                    } else {
                        (3, d.x, -d.z, ay)
                    }
                } else if d.z > 0.0 {
                    (4, d.x, -d.y, az)
                } else {
                    (5, -d.x, -d.y, az)
                };
                assert_eq!(f, face, "face of {d:?}");
                // Normalised device x runs with s, y against t.
                assert!((sc / ma - x).abs() < 1e-5, "s on face {face}");
                assert!((-tc / ma - y).abs() < 1e-5, "t on face {face}");
            }
        }
    }

    #[test]
    fn the_mass_model_moves_big_trees_less_and_slower_than_blades() {
        // The mass model's ordering: beech (heaviest) < pine < bare < blade's pieces.
        for (small, big) in [
            (SwingKind::Small, SwingKind::Broadleaf),
            (SwingKind::Small, SwingKind::Conifer),
            (SwingKind::Conifer, SwingKind::Broadleaf),
        ] {
            let small = small.numbers();
            let big = big.numbers();
            assert!(
                big.amplitude < small.amplitude,
                "the bigger mass moves less: {big:?} vs {small:?}"
            );
            assert!(
                big.period > small.period,
                "the bigger mass is slower: {big:?} vs {small:?}"
            );
        }
        // The trunk's hinge: trees hold their lower half, blades bend whole.
        for tree in [
            SwingKind::Broadleaf,
            SwingKind::Conifer,
            SwingKind::Leafless,
        ] {
            assert!(tree.numbers().hinge >= 0.45, "{tree:?} keeps a stiff trunk");
            assert!(tree.numbers().period >= 4.0, "{tree:?} moves slow");
        }
        let blade = SwingKind::Small.numbers();
        assert!(blade.hinge < 0.05, "{blade:?} bends without a trunk hinge");
    }

    /// A leafless crown has no flutter at all; the leafy ones do.
    #[test]
    fn leafless_trees_do_not_flutter() {
        let bare = SwingKind::Leafless.numbers();
        assert_eq!(bare.flutter, 0.0, "{bare:?}");
        for leafy in [SwingKind::Broadleaf, SwingKind::Conifer, SwingKind::Small] {
            assert!(leafy.numbers().flutter > 0.0, "flutter === 0 is only bare");
        }
    }

    #[test]
    fn the_species_read_the_names() {
        assert_eq!(
            SwingKind::of_name("nature_tree_dead_m03"),
            SwingKind::Leafless
        );
        assert_eq!(
            SwingKind::of_name("nature_tree_pine_10"),
            SwingKind::Conifer
        );
        assert_eq!(
            SwingKind::of_name("nature_tree_oak_01"),
            SwingKind::Broadleaf
        );
        assert_eq!(SwingKind::of_name("nature_bush_reed"), SwingKind::Small);
        // The bare words win over the leaf words: a dead bush does not flutter.
        assert_eq!(SwingKind::of_name("nature_bush_dead"), SwingKind::Leafless);
        // Round 39: the bald, burnt and cut trees are bare wood; hedges and lenya are leafy.
        for bare in [
            "nature_tree_bald_large",
            "nature_tree_burned_thin2",
            "nature_bush_cassia_burnt_01",
            "nature_tree_fir_chopped",
            "nature_treecut1",
        ] {
            assert_eq!(SwingKind::of_name(bare), SwingKind::Leafless, "{bare}");
        }
        assert_eq!(SwingKind::of_name("nature_hedge_normal"), SwingKind::Small);
        assert_eq!(SwingKind::of_name("nature_lenya_03"), SwingKind::Small);
    }

    #[test]
    fn the_clouds_drift_along_their_direction() {
        let [u, v] = cloud_drift(100.0);
        // A quarter turn: along +v, 6/143 repeats a second, so ~4.2 repeats over 100 s —
        // unwrapped (RENDER-03-15: the offset the noise reads whole, a wrap would pop it).
        assert!(u.abs() < 1e-4, "{u}");
        assert!((v - 4.195_804).abs() < 1e-4, "{v}");
    }

    #[test]
    fn one_wind_blows_the_clouds_water_and_plants_the_same_way() {
        // `wind()` reads the scenario override (`wind::set_wind_override`, RENDER-04); the
        // shared TEST_LOCK keeps this module's own wind tests from setting one underneath.
        let _guard = crate::wind::TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The weather's cloud layer (a quarter turn, speed 0.2): +v at 4 + 10 * 0.2 units/s.
        let w = wind();
        assert!(w.direction[0].abs() < 1e-5, "{:?}", w.direction);
        assert!((w.direction[1] - 1.0).abs() < 1e-5);
        assert!((w.speed - 6.0).abs() < 1e-5);
        // The shipped weather is a light breeze, not a gust: (6 - 2) / 12.
        assert!((w.sway_strength() - (4.0 / 12.0)).abs() < 1e-5);
        // The storm kinds' 22 u/s saturate the gust; calm 3 u/s barely stirs.
        let storm = Wind {
            direction: w.direction,
            speed: 22.0,
        };
        assert!((storm.sway_strength() - 1.0).abs() < 1e-5);
        let calm = Wind {
            direction: w.direction,
            speed: 3.0,
        };
        assert!((calm.sway_strength() - (1.0 / 12.0)).abs() < 1e-5);
        // The water's swell waves travel the same way (the spectrum's cosine is towards it).
        let spectrum = crate::fluid::ocean_spectrum(w, 1);
        let energy: f32 = spectrum
            .iter()
            .flatten()
            .map(|wave| {
                let kl = wave.k[0].hypot(wave.k[1]);
                if kl <= 0.0 {
                    0.0
                } else {
                    let cos = (wave.k[0] * w.direction[0] + wave.k[1] * w.direction[1]) / kl;
                    (wave.amplitude * cos).max(0.0)
                }
            })
            .sum();
        assert!(energy > 0.0, "no wave runs with the wind");
        // And the cloud drift's 100 s step is along the same axis (see above).
        let [u, v] = cloud_drift(100.0);
        assert!((v - 4.195_804).abs() < 1e-4, "{u} {v}");
    }
}
