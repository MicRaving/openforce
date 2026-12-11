// SPDX-License-Identifier: GPL-3.0-or-later
//! Water (RENDER-01-04, RENDER-01-13): the lakes the map's chunk `0x28` floods and the open sea
//! around the island, drawn by the water pipeline (`crate::shaders`, `WATER_WGSL`).
//!
//! A source `(x, y, depth, kind)` raises a level of `height(x, y) + depth` and floods the cells
//! below it (MAP-01-10, applied by `sf_game` when the world is built: those cells carry the Water
//! flag). The surface is flat at that level. It is drawn over every flooded cell and two rings of
//! cells around them, so it meets the shore under the terrain; the ground above the level hides
//! the rest.
//!
//! Since M-A L4 fluid-l4 the surface moves: the sea is a spectral ocean on a camera-following
//! grid, the lakes and the shore carry a wave simulation that figures and impacts disturb
//! (`crate::fluid`, RENDER-01-15). The level and extent rules above are unchanged.
//!
//! Since M-A L4 water-l4 the surface mirrors the scene (RENDER-01-23): a mirrored camera draws the
//! sky, the terrain and the opaque objects into a half-resolution target, and the water samples it
//! in screen space, bent by the surface's normal, under the Fresnel; the opaque depth resolves to
//! a soft shoreline. The engine's water data (colours, the two normal layers, the sea and lake
//! bodies) is unchanged.
//!
//! Around the island the original shows open water to the horizon, under the void (tile-0) cells
//! the terrain leaves out. Its source is not found yet; ours: a sea plane at [`SEA_LEVEL`] across
//! the map and well beyond it.
//!
//! **The look.** The original draws its ocean, when the card has shaders, with two scrolling
//! normal maps, `texture\waternormal.dds` and `texture\waternormal2.dds` (the ocean's set-up
//! 0x00892CB0 loads them and gives the layers scale 1.0 / 1.1, direction 1.0 / 1.1 turns and
//! speed 0.01 / 0.011: the same `(scale, direction, speed)` triple `Ocean:SetLayer` takes,
//! 0x00893950, where the direction is `2 pi x` radians and the speed the drift's length). Lakes
//! take `Lake.Water`'s layers `(0.9, 0.75, 0.01)` and `(1.0, 0.25, 0.0001)` and its waves
//! `SetWaves(1.0, 0.1, 0.1)` (density, amplitude, speed); the sea's `Ocean:SetWaves(0.008, 0,
//! 0.05)` has no amplitude. The body colours are `Ocean:SetColor(70, 80, 80, 255)` (`AtmoInit`)
//! and `Lake.Water:SetColor(50, 60, 255, 200)` (`script/conlakesinit.lua`). The lake's shipped
//! material `landscape_lake_cube` pairs a cube map (`landscape_lake_cube.dds`, a cloudy sky) with
//! the bump map `landscape_lake_water_bm`: the original's water is a bump-environment-mapped
//! reflection of the sky. The shading itself (how the layers combine, the reflection and its
//! Fresnel, the shore) is not decoded: ours, RENDER-01-13.

use crate::art::Art;
use crate::math::Mat4;
use crate::scene::{
    Blend, Environment, Material, Mesh, Node, NodeKind, Scene, Shading, SubMeshRange, TextureData,
    TexturePixels, Vertex, WaterBody,
};
use crate::std_camera::{CELL_SIZE, HEIGHT_UNIT};
use sf_view::{cell_flags, Cell, TerrainView};
use std::collections::BTreeSet;

/// `Lake.Water:SetColor(50, 60, 255, 200)` (`script/conlakesinit.lua`).
pub const WATER_COLOUR: [u8; 4] = [50, 60, 255, 200];
/// `Ocean:SetColor(70, 80, 80, 255)` (`script/ConWeatherInit.lua`, `AtmoInit`).
pub const OCEAN_COLOUR: [u8; 4] = [70, 80, 80, 255];
/// The sea plane's level in raw height units (ours).
pub const SEA_LEVEL: u16 = 3;
/// How many cells around its flooded cells a lake's surface is drawn (ours: the moving
/// surface, RENDER-01-15, must end under the bank, not in the open).
const RING: i32 = 2;
/// How many map sides the sea reaches beyond the map on every side (ours: to the horizon).
const SEA_REACH: f32 = 2.0;
/// The ocean's two normal maps (0x00892CB0).
pub const NORMAL_TEXTURES: [&str; 2] = ["waternormal", "waternormal2"];
/// Weather 0's cloud layer (`Atmosphere:WeatherCloudLayer("sky_layer_cirrus.msh", ...)`).
pub const CLOUD_TEXTURE: &str = "sky_layer_cirrus";
/// The engine's own sky dome texture (RENDER-02-09): the shipped `sky_layer1` the day sky is
/// textured with.
pub const SKY_LAYER_TEXTURE: &str = "sky_layer1";
/// The engine's star sprite (RENDER-02-09): the round soft `sky_star` the night stamps per star.
pub const STAR_TEXTURE: &str = "sky_star";

/// One scrolling normal layer: `(scale, direction in turns, speed)` as `SetLayer` takes them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterLayer {
    pub scale: f32,
    pub direction: f32,
    pub speed: f32,
}

/// The ocean's layers when it draws with shaders (0x00892CB0).
pub const OCEAN_LAYERS: [WaterLayer; 2] = [
    WaterLayer {
        scale: 1.0,
        direction: 1.0,
        speed: 0.01,
    },
    WaterLayer {
        scale: 1.1,
        direction: 1.1,
        speed: 0.011,
    },
];
/// `Lake.Water`'s layers (`script/conlakesinit.lua`).
pub const LAKE_LAYERS: [WaterLayer; 2] = [
    WaterLayer {
        scale: 0.9,
        direction: 0.75,
        speed: 0.01,
    },
    WaterLayer {
        scale: 1.0,
        direction: 0.25,
        speed: 0.0001,
    },
];
/// `Lake.Water:SetWaves(1.0, 0.1, 0.1)`: density, amplitude, speed.
pub const LAKE_WAVES: [f32; 3] = [1.0, 0.1, 0.1];
/// World units one normal-map repeat covers at scale 1 (ours: the engine's layer meshes, e.g.
/// `test_ocean_relief_4.msh`, are 11 units square).
pub const LAYER_TILE: f32 = 11.0;
/// The layers' speed taken as repeats per second times this (ours: the engine's unit is not read;
/// the owner's "not intensely moving" sets it to 0.6, so the sea's 0.01/0.011 are 0.006/0.0066
/// repeats a second, i.e. a repeat of 11 units in 167/152 s, and the lake's 0.01/0.0001 are
/// 0.006/0.00006, i.e. 167 s / 4.6 h).
pub const LAYER_SPEED_UNIT: f32 = 0.6;

impl WaterLayer {
    /// The layer's texture offset after `seconds`, in repeats wrapped to `0..1` (ours: the drift
    /// runs along the direction at the speed).
    pub fn offset(self, seconds: f32) -> [f32; 2] {
        let angle = self.direction * std::f32::consts::TAU;
        let d = self.speed * LAYER_SPEED_UNIT * seconds;
        [
            (angle.cos() * d).rem_euclid(1.0),
            (angle.sin() * d).rem_euclid(1.0),
        ]
    }
}

/// The weathers' own cloud layers (RENDER-03-20, `ConWeatherInit.lua`'s `WeatherCloudLayer`):
/// weather 1 (Cloudy) and the desert/lava-bright/swamp fogs draw `sky_layer3`, weather 2
/// (Storm), the lava fog and the lava night `sky_layer2`.
pub const CLOUD_LAYER_TEXTURES: [&str; 3] = [CLOUD_TEXTURE, "sky_layer3", "sky_layer2"];

/// The renderer's water and sky art from the install: the two normal maps and the cloud layers,
/// packed for the sky (RENDER-03-20, [`pack_cloud_layers`]).
pub fn environment(art: &Art) -> Environment {
    let [cirrus, layer3, layer2] = CLOUD_LAYER_TEXTURES.map(|n| art.decoded_texture(n));
    let [detail, sun, moon] = CLASSIC_SKY_TEXTURES.map(|n| art.decoded_texture(n));
    Environment {
        water_normals: NORMAL_TEXTURES.map(|n| art.decoded_texture(n)),
        clouds: pack_cloud_layers([cirrus.as_ref(), layer3.as_ref(), layer2.as_ref()]),
        sky_layer: art.decoded_texture(SKY_LAYER_TEXTURE),
        star: art.decoded_texture(STAR_TEXTURE),
        classic_sky: classic_sky_atlas([detail.as_ref(), sun.as_ref(), moon.as_ref()]),
        glare: {
            let [halo, flare] = crate::shafts::GLARE_TEXTURES.map(|n| art.decoded_texture(n));
            crate::shafts::glare_atlas([halo.as_ref(), flare.as_ref()])
        },
        lake_frames: lake_frame_atlas(
            &(0..LAKE_FRAMES)
                .map(|i| art.decoded_texture(&format!("water/wm_{i:04}")))
                .collect::<Vec<_>>(),
        ),
    }
}

/// The original sky's textures (lane classic-r39, C9; the sky's constructor 0x007AC590): the
/// dome's material is `sky_detail`'s (its builder 0x007AE710 copies the last mesh loaded into
/// `+0x27C`), the sun and the moon billboards (0x007AF7D0) `sky_sun` and `sky_moon`.
pub const CLASSIC_SKY_TEXTURES: [&str; 3] = ["sky_detail", "sky_sun", "sky_moon"];
/// The side of one tile of the original sky's atlas, texels (the shipped art's own 256).
pub const CLASSIC_SKY_TILE: u32 = 256;
/// The original lakes' bump frames (`water\wm_%04d`, 0x00B09170): 64 of them.
pub const LAKE_FRAMES: usize = 64;
/// One bump frame's side, texels.
pub const LAKE_FRAME_SIDE: u32 = 64;

/// One texture's RGBA8 texels resampled (nearest) to a square of `side`, or `fallback` everywhere.
fn square_texels(texture: Option<&TextureData>, side: u32, fallback: [u8; 4]) -> Vec<u8> {
    let side = side as usize;
    let mut out = Vec::with_capacity(side * side * 4);
    let source = texture.and_then(|t| {
        let px = t.texels().ok()?;
        let (w, h) = (t.width as usize, t.height as usize);
        (w > 0 && h > 0 && px.len() >= w * h * 4).then(|| (px.into_owned(), w, h))
    });
    for y in 0..side {
        for x in 0..side {
            let texel = source.as_ref().and_then(|(px, w, h)| {
                let sx = x * w / side;
                let sy = y * h / side;
                let i = (sy * w + sx) * 4;
                px.get(i..i + 4)
            });
            out.extend_from_slice(texel.unwrap_or(&fallback));
        }
    }
    out
}

/// The original sky's three textures side by side ([`CLASSIC_SKY_TEXTURES`]); a missing one is
/// the shipped dome's grey (217) or a transparent billboard.
pub fn classic_sky_atlas(textures: [Option<&TextureData>; 3]) -> Option<TextureData> {
    if textures.iter().all(Option::is_none) {
        return None;
    }
    let side = CLASSIC_SKY_TILE as usize;
    let fallbacks = [[217, 217, 217, 255], [255, 255, 255, 0], [255, 255, 255, 0]];
    let tiles: Vec<Vec<u8>> = textures
        .iter()
        .zip(fallbacks)
        .map(|(t, f)| square_texels(*t, CLASSIC_SKY_TILE, f))
        .collect();
    let mut out = Vec::with_capacity(side * side * 4 * tiles.len());
    for y in 0..side {
        for tile in &tiles {
            out.extend_from_slice(tile.get(y * side * 4..(y + 1) * side * 4).unwrap_or(&[]));
        }
    }
    Some(TextureData {
        name: "classic_sky_atlas".to_string(),
        width: CLASSIC_SKY_TILE * tiles.len() as u32,
        height: CLASSIC_SKY_TILE,
        pixels: TexturePixels::rgba(out),
        verdicts: None,
    })
}

/// The original lakes' bump frames in an 8 x 8 atlas (frame `i` at column `i % 8`, row `i / 8`);
/// a missing frame is the flat normal. `None` when the install has none.
pub fn lake_frame_atlas(frames: &[Option<TextureData>]) -> Option<TextureData> {
    if frames.iter().all(Option::is_none) {
        return None;
    }
    let side = LAKE_FRAME_SIDE as usize;
    let atlas = side * 8;
    let mut out = vec![0u8; atlas * atlas * 4];
    for i in 0..LAKE_FRAMES {
        let tile = square_texels(
            frames.get(i).and_then(Option::as_ref),
            LAKE_FRAME_SIDE,
            [128, 128, 255, 255],
        );
        let (cx, cy) = (i % 8, i / 8);
        for y in 0..side {
            let src = tile.get(y * side * 4..(y + 1) * side * 4).unwrap_or(&[]);
            let start = ((cy * side + y) * atlas + cx * side) * 4;
            if let Some(dst) = out.get_mut(start..start + src.len()) {
                dst.copy_from_slice(src);
            }
        }
    }
    Some(TextureData {
        name: "lake_frame_atlas".to_string(),
        width: atlas as u32,
        height: atlas as u32,
        pixels: TexturePixels::rgba(out),
        verdicts: None,
    })
}

/// The three weathers' cloud layers in one texture (RENDER-03-20, C7): `r` the cirrus, `g`
/// `sky_layer3`, `b` `sky_layer2`, `a` the cirrus again, at the first present layer's size. Each
/// channel is the layer's intensity: the luminance of an opaque layer (the shipped `*_l8.tga`
/// decode to `(L, L, L, 255)`, so their alpha says nothing), else its alpha. A missing layer
/// copies the cirrus's channel, so the sky never blends towards a blank; no layer at all is
/// `None` (the sky's fallback texel).
pub fn pack_cloud_layers(layers: [Option<&TextureData>; 3]) -> Option<TextureData> {
    let sources = layers.map(|t| t.and_then(LayerTexels::of));
    let (width, height) = sources
        .iter()
        .flatten()
        .map(|l| (l.width, l.height))
        .next()?;
    let mut out = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for y in 0..height {
        for x in 0..width {
            let values = sources
                .each_ref()
                .map(|l| l.as_ref().map(|l| l.intensity(x, y, width, height)));
            // The cirrus, else the first present layer, stands in for a missing one.
            let base = values.iter().flatten().next().copied().unwrap_or(0);
            let [c, g, b] = values.map(|v| v.unwrap_or(base));
            out.extend_from_slice(&[c, g, b, c]);
        }
    }
    Some(TextureData {
        name: "sky_layers_packed".to_string(),
        width,
        height,
        pixels: TexturePixels::rgba(out),
        verdicts: None,
    })
}

/// One cloud layer's decoded texels and which channel carries its intensity.
struct LayerTexels<'a> {
    width: u32,
    height: u32,
    texels: &'a [u8],
    /// 0 (the luminance) for an opaque layer, 3 (the alpha) for a translucent one.
    channel: usize,
}

impl<'a> LayerTexels<'a> {
    fn of(texture: &'a TextureData) -> Option<Self> {
        let texels = texture.rgba8()?;
        let (width, height) = (texture.width, texture.height);
        if width == 0 || height == 0 || texels.len() != (width as usize) * (height as usize) * 4 {
            return None;
        }
        let opaque = texels.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
        Some(LayerTexels {
            width,
            height,
            texels,
            channel: if opaque { 0 } else { 3 },
        })
    }

    /// The nearest texel's intensity at the packed texel `(x, y)` of a `width x height` pack.
    fn intensity(&self, x: u32, y: u32, width: u32, height: u32) -> u8 {
        let scale = |at: u32, of: u32, to: u32| {
            (u64::from(at) * u64::from(to) / u64::from(of.max(1))).min(u64::from(to - 1))
        };
        let sx = scale(x, width, self.width);
        let sy = scale(y, height, self.height);
        let at = ((sy * u64::from(self.width) + sx) * 4) as usize + self.channel;
        self.texels.get(at).copied().unwrap_or(0)
    }
}

/// Which of the engine's four lake bodies a lake is (RENDER-01-04b): `CDrwLakes` holds
/// `Lake.Water`, `Lake.Swamp`, `Lake.Lava` and `Lake.Ice` (tolua 0x007C8C40 / 0x007C8BF0 /
/// 0x007C8BA0 / 0x007C8B50, members `+0x44` / `+0x188` / `+0x2CC` / `+0x410`), and the lake build
/// (0x0088D880) gives each world lake the body its render-path word names (0x00751D80: the lake's
/// `+0x08`), 0 Water, 1 Swamp, 2 Lava, 3 Ice; any other value builds no surface. That word is the
/// chunk-`0x28` source's `param` byte (the loader 0x007527C0 stores it at `+0x08`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LakeKind {
    #[default]
    Water,
    Swamp,
    Lava,
    Ice,
}

impl LakeKind {
    /// The body a chunk-`0x28` `param` byte selects; `None` for a value the engine's switch has
    /// no case for (no surface is built).
    pub fn from_param(param: u8) -> Option<LakeKind> {
        match param {
            0 => Some(LakeKind::Water),
            1 => Some(LakeKind::Swamp),
            2 => Some(LakeKind::Lava),
            3 => Some(LakeKind::Ice),
            _ => None,
        }
    }

    /// Whether the water pipeline draws the body. Lava is its own surface ([`lava_mesh`]);
    /// swamp and ice are still drawn as `Lake.Water` (their own layers are not drawn yet).
    pub fn is_water(self) -> bool {
        self != LakeKind::Lava
    }
}

/// `Lake.Lava`'s layer 0 (`script/conlakesinit.lua`: `SetLayer(0, "landscape_lake_lava1.msh",
/// 1.1, 0.25, 0.3)`; layer 1 is the invisible `system_element_invis.msh`). The layer mesh's
/// material draws the texture `landscape_lake_lava1` `ONE_ONE` (`mesh/landscape_lake_lava1.msh`).
pub const LAVA_LAYER: WaterLayer = WaterLayer {
    scale: 1.1,
    direction: 0.25,
    speed: 0.3,
};
/// The texture of `Lake.Lava`'s layer.
pub const LAVA_TEXTURE: &str = "landscape_lake_lava1";

/// One lake: its surface level (raw height units), the cells it covers and its body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lake {
    pub level: u32,
    pub cells: BTreeSet<Cell>,
    pub kind: LakeKind,
}

/// The engine's per-part bump window (`SetEffect`'s second argument, 10 s) and the 15-bit LCG
/// its next window is drawn with (RENDER-01-58, 0x0088DC60 / 0x0088DAA0).
pub const LAKE_WINDOW: f32 = 10.0;

/// One lake part's bump animation window (RENDER-01-58): the engine gives each mesh part a
/// 10 s window that a per-lake 15-bit LCG seeds, and the part's bump animation only advances
/// inside it (`0x0088E250` re-seeds an expired part's window and redraws the part in the new
/// one). `phase` is where this part's first window starts and `pause` the length of the pause
/// between two windows, both in seconds.
///
/// Ours: the engine's window is redrawn every time it expires, from a stream of LCG values; the
/// renderer cannot replay that stream, so one draw of the lake's own LCG seeds the first window
/// and the pause, and every period repeats them. The seed is the lake's smallest cell, so a
/// map's parts keep their own phases between loads and replays (the engine's initial +0x44
/// state is not traced).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LakeAnim {
    pub phase: f32,
    pub pause: f32,
}

impl LakeAnim {
    /// No window: everything that is not a lake.
    pub const NONE: LakeAnim = LakeAnim {
        phase: 0.0,
        pause: 0.0,
    };

    /// The window of one lake part, from the lake's own smallest cell.
    pub fn of(lake: &Lake) -> LakeAnim {
        let (x, y) = lake.cells.iter().next().map_or((0, 0), |c| (c.x, c.y));
        let seed = ((u32::from(x) << 16) | u32::from(y))
            .wrapping_mul(0x9E37_79B1)
            .wrapping_add(lake.level)
            & 0x7fff;
        let first = lake_lcg_step(seed);
        let second = lake_lcg_step(first);
        // `r = state / 32767` scaled by the window (0x0088DAA0).
        let share = |state: u32| (state as f32 / 32767.0) * LAKE_WINDOW;
        LakeAnim {
            phase: share(first),
            pause: share(second),
        }
    }

    /// The pair the shader reads (`Material::lake_anim`).
    pub fn pair(self) -> [f32; 2] {
        [self.phase, self.pause]
    }
}

/// One step of the lake's 15-bit LCG (`0x0088DC60`: `(0x00BC614E - state * 0x3E39B193) >> 16`,
/// masked to 15 bits; the multiply is modulo `2^32`).
pub fn lake_lcg_step(state: u32) -> u32 {
    (0x00BC_614E_u32.wrapping_sub(state.wrapping_mul(0x3E39_B193)) >> 16) & 0x7fff
}

/// The lakes of a world: for each `0x28` source whose cell the world flooded, the 8-connected
/// Water cells below its level.
pub fn lakes<T: TerrainView + ?Sized>(world: &T, seeds: &[sf_map::RegionSeed]) -> Vec<Lake> {
    let mut out: Vec<Lake> = Vec::new();
    let mut claimed: BTreeSet<Cell> = BTreeSet::new();
    for seed in seeds {
        let source = Cell::new(seed.w0, seed.w1);
        let Some(kind) = LakeKind::from_param(seed.b0) else {
            continue;
        };
        if !world.contains(source)
            || world.flags(source) & cell_flags::WATER == 0
            || claimed.contains(&source)
        {
            continue;
        }
        let level = u32::from(world.height(source)) + u32::from(seed.w2);
        let mut cells = BTreeSet::new();
        let mut queue = vec![source];
        cells.insert(source);
        while let Some(cell) = queue.pop() {
            for d in 0..8 {
                let Some(n) = cell.step(sf_view::Direction::new(d)) else {
                    continue;
                };
                if !world.contains(n)
                    || world.flags(n) & cell_flags::WATER == 0
                    || u32::from(world.height(n)) >= level
                    || !cells.insert(n)
                {
                    continue;
                }
                queue.push(n);
            }
        }
        claimed.extend(cells.iter().copied());
        out.push(Lake { level, cells, kind });
    }
    out
}

/// The surface mesh of the water, in renderer space: one submesh per lake part (each covered
/// cell, the flooded cells and the two rings around them, cut into `LAKE_SUBDIVISION`² quads at
/// each lake's level; RENDER-01-58's per-part bump windows, `crate::water::LakeAnim`), then the
/// sea (one quad around the whole map; the renderer draws the sea as its own camera-following
/// grid, `crate::fluid`), then every lake again as its second, darker pass (RENDER-01-58): the
/// same index range with the part's second material. The UVs are the cell coordinates. The
/// submeshes' material slots are the order [`add_water`] pushes the materials in.
pub fn water_mesh(lakes: &[Lake], side: u16) -> Mesh {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut parts: Vec<(usize, usize)> = Vec::new();
    for lake in lakes.iter().filter(|l| l.kind.is_water()) {
        let first = indices.len();
        push_lake_surface(lake, side, &mut vertices, &mut indices);
        if indices.len() > first {
            parts.push((first, indices.len() - first));
        }
    }
    // The sea: one quad around the whole map, at the fluid's sea plane (the same height the
    // sea's vertex stage draws, `crate::fluid::sea_level`: the mesh's own y is not read there,
    // but the scene geometry and the shaders should agree).
    let size = f32::from(side) * CELL_SIZE;
    let far = size * SEA_REACH;
    let h = crate::fluid::sea_level();
    let sea_first = indices.len();
    let base = vertices.len() as u32;
    for (x, z) in [
        (-far, -far),
        (size + far, -far),
        (-far, size + far),
        (size + far, size + far),
    ] {
        vertices.push(Vertex {
            position: [x, h, z],
            normal: [0.0, 1.0, 0.0],
            uv: [x / CELL_SIZE, z / CELL_SIZE],
        });
    }
    indices.extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
    let sea_count = indices.len() - sea_first;
    // The materials, in the order `add_water` pushes them: every part's first pass, the sea,
    // then every part's second pass.
    let mut submeshes = Vec::with_capacity(parts.len() * 2 + 1);
    for (i, (first, count)) in parts.iter().enumerate() {
        submeshes.push(SubMeshRange {
            first_index: *first,
            index_count: *count,
            material: i,
        });
    }
    let sea_material = parts.len();
    submeshes.push(SubMeshRange {
        first_index: sea_first,
        index_count: sea_count,
        material: sea_material,
    });
    for (i, (first, count)) in parts.iter().enumerate() {
        submeshes.push(SubMeshRange {
            first_index: *first,
            index_count: *count,
            material: sea_material + 1 + i,
        });
    }
    Mesh {
        name: "water".to_string(),
        submeshes,
        vertices,
        indices,
        skin: None,
    }
}

/// The surface of the lava lakes (RENDER-01-04b), built as the lakes' (their cells and two
/// rings, at their level; UVs the cell coordinates), one submesh of material 0; `None` when the
/// map has no lava lake.
pub fn lava_mesh(lakes: &[Lake], side: u16) -> Option<Mesh> {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for lake in lakes.iter().filter(|l| l.kind == LakeKind::Lava) {
        push_lake_surface(lake, side, &mut vertices, &mut indices);
    }
    if indices.is_empty() {
        return None;
    }
    Some(Mesh {
        name: "lava".to_string(),
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: indices.len(),
            material: 0,
        }],
        vertices,
        indices,
        skin: None,
    })
}

/// One lake's surface quads: each covered cell (the flooded cells and two rings) cut into
/// `LAKE_SUBDIVISION`² quads at the lake's level.
fn push_lake_surface(lake: &Lake, side: u16, vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>) {
    {
        let mut covered: BTreeSet<(u16, u16)> = BTreeSet::new();
        for c in &lake.cells {
            for dy in -RING..=RING {
                for dx in -RING..=RING {
                    let (x, y) = (i32::from(c.x) + dx, i32::from(c.y) + dy);
                    if (0..i32::from(side) - 1).contains(&x)
                        && (0..i32::from(side) - 1).contains(&y)
                    {
                        covered.insert((x as u16, y as u16));
                    }
                }
            }
        }
        let h = lake.level as f32 * HEIGHT_UNIT;
        // Each cell cut into quads, so the moving surface (RENDER-01-15) bends with its waves.
        let n = crate::fluid::LAKE_SUBDIVISION;
        let row = u32::from(n) + 1;
        for (x, y) in covered {
            let base = vertices.len() as u32;
            for j in 0..=n {
                for i in 0..=n {
                    let gx = f32::from(x) + f32::from(i) / f32::from(n);
                    let gy = f32::from(y) + f32::from(j) / f32::from(n);
                    vertices.push(Vertex {
                        position: [gx * CELL_SIZE, h, gy * CELL_SIZE],
                        normal: [0.0, 1.0, 0.0],
                        uv: [gx, gy],
                    });
                }
            }
            for j in 0..u32::from(n) {
                for i in 0..u32::from(n) {
                    let a = base + j * row + i;
                    let (b, c, d) = (a + 1, a + row, a + row + 1);
                    indices.extend_from_slice(&[a, c, b, b, c, d]);
                }
            }
        }
    }
}

/// The material of the lava lakes (RENDER-01-04b): `Lake.Lava`'s layer texture
/// ([`LAVA_TEXTURE`]) over the whole surface, opaque, with the texture as its own light so it
/// glows at night. Its repeat follows our water layers' convention ([`LAYER_TILE`] x the layer's
/// scale); how the engine combines the body colour `SetColor(20, 20, 20, 250)` with the `ONE_ONE`
/// layer, and the layer's drift, are not drawn (ours: a still surface).
///
/// SF2 ships its own `lava_01`/`lava_02.tga` and has no `landscape_lake_lava1`, so a scene can
/// give the lava look a texture slot of its own ([`lava_material_with`]): the same material over
/// any picture a caller resolved into the scene's texture list (SF2-RENDER-WATER, render30). SF1
/// stays on [`LAVA_TEXTURE`], so its lava is unchanged.
/// SF1's lava material: [`lava_material_with`] at `Lake.Lava`'s layer scale. A caller whose install
/// ships no `landscape_lake_lava1` uses [`lava_material_with`] with its own picture and tiling.
pub fn lava_material(texture: Option<usize>) -> Material {
    lava_material_with(texture, LAYER_TILE * LAVA_LAYER.scale / CELL_SIZE)
}

/// [`lava_material`] with the picture's own repeat in cells: SF1's layer picture needs the layer
/// scale's tiling (`LAYER_TILE` x `LAVA_LAYER.scale` / `CELL_SIZE` = 8.64 cells), a caller's own
/// (SF2's `lava_01`, an arbitrary size) its own. One texture turn per `repeat_cells` cells.
pub fn lava_material_with(texture: Option<usize>, repeat_cells: f32) -> Material {
    Material {
        texture,
        uv_scale: [1.0 / repeat_cells; 2],
        blend: Blend::Opaque,
        depth_write: true,
        self_illum: [1.0; 3],
        emission: [0.0; 3],
        ..Material::flat(Some("lava".to_string()), [1.0; 4])
    }
}

/// The material of a water body: its colour (the script's bytes) and the water shading. A lake
/// part carries its own bump window ([`LakeAnim`]); the second pass is the same material with the
/// `LakeSecond` body (RENDER-01-58).
fn water_material(body: WaterBody, lake_anim: LakeAnim) -> Material {
    let (name, colour) = match body {
        WaterBody::Sea => ("sea", OCEAN_COLOUR),
        WaterBody::Lake => ("lake", WATER_COLOUR),
        WaterBody::LakeSecond => ("lake_second", WATER_COLOUR),
    };
    Material {
        blend: Blend::Alpha,
        depth_write: false,
        shading: Shading::Water(body),
        lake_anim: lake_anim.pair(),
        ..Material::flat(Some(name.to_string()), colour.map(|c| f32::from(c) / 255.0))
    }
}

/// Add the water to the scene as one translucent node, and the environment art when the
/// install is at hand. Returns the number of lake cells.
pub(crate) fn add_water<T: TerrainView + ?Sized>(
    world: &T,
    seeds: &[sf_map::RegionSeed],
    art: Option<&Art>,
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
) -> usize {
    let lakes = lakes(world, seeds);
    let cells: usize = lakes.iter().map(|l| l.cells.len()).sum();
    let mut mesh = water_mesh(&lakes, world.size());
    if mesh.indices.is_empty() {
        return 0;
    }
    if let Some(art) = art {
        scene.environment = Some(environment(art));
    }
    // The materials in the mesh's submesh order ([`water_mesh`]): every lake part's first
    // pass, then the sea, then every part's second (darker) pass (RENDER-01-58).
    let anims: Vec<LakeAnim> = lakes
        .iter()
        .filter(|l| l.kind.is_water())
        .map(LakeAnim::of)
        .collect();
    let first = scene.materials.len();
    for anim in &anims {
        scene.materials.push(water_material(WaterBody::Lake, *anim));
    }
    scene
        .materials
        .push(water_material(WaterBody::Sea, LakeAnim::NONE));
    for anim in &anims {
        scene
            .materials
            .push(water_material(WaterBody::LakeSecond, *anim));
    }
    for sm in &mut mesh.submeshes {
        sm.material += first;
    }
    scene.meshes.push(mesh.into());
    scene.push_node(Node {
        mesh: scene.meshes.len() - 1,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Terrain,
        label: "water".to_string(),
        skinned: false,
    });
    base_transforms.push(Mat4::IDENTITY);
    // The lava lakes (RENDER-01-04b, O5-35): their own opaque surface, never the water's.
    if let Some(mut lava) = lava_mesh(&lakes, world.size()) {
        let texture = art
            .and_then(|a| a.decoded_texture(LAVA_TEXTURE))
            .map(|mut t| {
                if t.verdicts.is_none() {
                    t.verdicts = t.verdicts();
                }
                scene.textures.push(t);
                scene.textures.len() - 1
            });
        let material = scene.materials.len();
        scene.materials.push(lava_material(texture));
        for sm in &mut lava.submeshes {
            sm.material = material;
        }
        scene.meshes.push(lava.into());
        scene.push_node(Node {
            mesh: scene.meshes.len() - 1,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Terrain,
            label: "lava".to_string(),
            skinned: false,
        });
        base_transforms.push(Mat4::IDENTITY);
    }
    cells
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn grey(name: &str, width: u32, height: u32, value: impl Fn(u32, u32) -> u8) -> TextureData {
        let mut px = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let l = value(x, y);
                px.extend_from_slice(&[l, l, l, 255]);
            }
        }
        TextureData {
            name: name.to_string(),
            width,
            height,
            pixels: TexturePixels::rgba(px),
            verdicts: None,
        }
    }

    /// C7 (RENDER-03-20): the three layers land in their own channels, the greyscale layers by
    /// their luminance (their alpha is a constant 255), a smaller layer stretched to the cirrus.
    #[test]
    fn the_cloud_layers_pack_into_their_own_channels() {
        let cirrus = grey("cirrus", 4, 4, |x, _| (x * 60) as u8);
        let layer3 = grey("layer3", 2, 2, |_, y| if y == 0 { 10 } else { 200 });
        let layer2 = grey("layer2", 4, 4, |_, _| 77);
        let packed = pack_cloud_layers([Some(&cirrus), Some(&layer3), Some(&layer2)]).unwrap();
        assert_eq!((packed.width, packed.height), (4, 4));
        let px = packed.rgba8().unwrap();
        let at = |x: usize, y: usize| &px[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4];
        assert_eq!(at(3, 0), &[180, 10, 77, 180]);
        assert_eq!(at(1, 3), &[60, 200, 77, 60]);
        // A missing layer copies the cirrus; nothing at all is no texture.
        let lone = pack_cloud_layers([Some(&cirrus), None, None]).unwrap();
        assert_eq!(&lone.rgba8().unwrap()[12..16], &[180, 180, 180, 180]);
        assert!(pack_cloud_layers([None, None, None]).is_none());
    }

    /// O5-35 (RENDER-01-04b): the chunk-`0x28` param byte selects the body (0x0088D880's
    /// switch on the lake's `+0x08`, which the loader 0x007527C0 fills from the byte). A lava lake
    /// is never part of the water mesh: it is its own opaque surface textured with `Lake.Lava`'s
    /// layer, glowing; an unknown byte builds no surface.
    #[test]
    fn a_lava_lake_is_drawn_as_lava_not_water() {
        assert_eq!(LakeKind::from_param(0), Some(LakeKind::Water));
        assert_eq!(LakeKind::from_param(1), Some(LakeKind::Swamp));
        assert_eq!(LakeKind::from_param(2), Some(LakeKind::Lava));
        assert_eq!(LakeKind::from_param(3), Some(LakeKind::Ice));
        assert_eq!(LakeKind::from_param(4), None);
        let lava = Lake {
            level: 150,
            cells: [Cell::new(5, 5)].into_iter().collect(),
            kind: LakeKind::Lava,
        };
        let water = Lake {
            level: 120,
            cells: [Cell::new(10, 10)].into_iter().collect(),
            kind: LakeKind::Water,
        };
        let lakes = [lava, water];
        let n = usize::from(crate::fluid::LAKE_SUBDIVISION);
        let per_lake = 25 * (n + 1) * (n + 1);
        // The water mesh holds the water lake and the sea only.
        let mesh = water_mesh(&lakes, 32);
        assert_eq!(mesh.vertices.len(), per_lake + 4);
        assert!(mesh.vertices[..per_lake]
            .iter()
            .all(|v| (v.position[1] - 1.2).abs() < 1e-6));
        // The lava mesh holds the lava lake at its level.
        let lava = lava_mesh(&lakes, 32).unwrap();
        assert_eq!(lava.vertices.len(), per_lake);
        assert!(lava
            .vertices
            .iter()
            .all(|v| (v.position[1] - 1.5).abs() < 1e-6));
        assert!(lava_mesh(&lakes[1..], 32).is_none());
        // Its material: opaque, depth-writing, self-lit, not the water shading.
        let m = lava_material(Some(3));
        assert_eq!(m.texture, Some(3));
        assert_eq!(m.blend, Blend::Opaque);
        assert!(m.depth_write);
        assert_eq!(m.shading, Shading::Standard);
        assert_eq!(m.self_illum, [1.0; 3]);
        assert!(m.uv_scale[0] > 0.0 && m.uv_scale[0] < 1.0);
    }

    /// SF2-RENDER-WATER (render30): a scene can give the lava look its own picture and tiling
    /// (`lava_material_with`). SF1's `lava_material` must stay exactly on `Lake.Lava`'s layer
    /// scale, so this pins the two together: the same material, and SF1's repeat is one texture
    /// turn per `LAYER_TILE * LAVA_LAYER.scale / CELL_SIZE` cells (8.64), not its reciprocal.
    #[test]
    fn a_lava_look_takes_a_texture_slot_of_its_own() {
        let sf1 = lava_material(Some(7));
        let api = lava_material_with(Some(7), LAYER_TILE * LAVA_LAYER.scale / CELL_SIZE);
        assert_eq!(
            sf1, api,
            "SF1's lava must be the API call with its own tiling"
        );
        let turn = LAYER_TILE * LAVA_LAYER.scale / CELL_SIZE;
        assert!(
            (sf1.uv_scale[0] - 1.0 / turn).abs() < 1e-6,
            "{:?}",
            sf1.uv_scale
        );
        assert!((turn - 8.642_858).abs() < 1e-3, "{turn}");
        // A caller's own picture and its own repeat: one turn per two cells.
        let own = lava_material_with(Some(12), 2.0);
        assert_eq!(own.texture, Some(12));
        assert_eq!(own.uv_scale, [0.5, 0.5]);
        // Everything else about the lava look is the same material.
        assert_eq!(own.blend, Blend::Opaque);
        assert!(own.depth_write);
        assert_eq!(own.self_illum, [1.0; 3]);
        assert_eq!(own.shading, Shading::Standard);
        assert_eq!(own.name, sf1.name);
    }

    #[test]
    fn a_lake_covers_its_cells_and_two_rings_around_them_at_its_level() {
        let lake = Lake {
            level: 150,
            cells: [Cell::new(5, 5)].into_iter().collect(),
            kind: LakeKind::Water,
        };
        let mesh = water_mesh(&[lake], 16);
        // 25 cells (the cell and two rings) of n x n quads and the sea quad, in three
        // submeshes: the lake's first pass, the sea and the lake's second (darker) pass, which
        // draws the same index range again (RENDER-01-58).
        let n = usize::from(crate::fluid::LAKE_SUBDIVISION);
        let cells = 25;
        let lake_vertices = cells * (n + 1) * (n + 1);
        assert_eq!(mesh.vertices.len(), lake_vertices + 4);
        assert_eq!(mesh.indices.len(), cells * n * n * 6 + 6);
        assert_eq!(mesh.submeshes.len(), 3);
        assert_eq!(mesh.submeshes[0].index_count, cells * n * n * 6);
        assert_eq!(mesh.submeshes[1].material, 1);
        assert_eq!(mesh.submeshes[1].index_count, 6);
        assert_eq!(mesh.submeshes[2].material, 2);
        assert_eq!(mesh.submeshes[2].first_index, 0);
        assert_eq!(mesh.submeshes[2].index_count, cells * n * n * 6);
        assert!(mesh.vertices[..lake_vertices]
            .iter()
            .all(|v| (v.position[1] - 1.5).abs() < 1e-6));
        // The sea plane sits at the fluid's own sea plane (`sea_level`, 2.58: the engine's
        // `Ocean:SetLevel(3)` plus the owner-directed 2 m seam cover of RENDER-01-13).
        assert!(mesh.vertices[lake_vertices..]
            .iter()
            .all(|v| (v.position[1] - crate::fluid::sea_level()).abs() < 1e-5));
        // The cells' corners: the lake spans cells 3..8.
        let xs: Vec<f32> = mesh.vertices[..lake_vertices]
            .iter()
            .map(|v| v.uv[0])
            .collect();
        assert!(xs.iter().all(|&x| (3.0..=8.0).contains(&x)));
        // The sea quad is one flat plane at the fluid's sea level (`sea_level`: the engine's
        // `Ocean:SetLevel(3)` raw level with our offset = 2.58, the owner-directed 2 m
        // seam cover of RENDER-01-13).
        let sea = crate::fluid::sea_level();
        assert!((sea - 2.58).abs() < 1e-6, "{sea}");
        assert!(mesh.vertices[lake_vertices..]
            .iter()
            .all(|v| (v.position[1] - sea).abs() < 1e-6));
    }

    #[test]
    fn the_layers_drift_along_their_direction() {
        // Layer 0 of the ocean points along +u (one whole turn).
        let [u, v] = OCEAN_LAYERS[0].offset(10.0);
        let d = OCEAN_LAYERS[0].speed * LAYER_SPEED_UNIT * 10.0;
        assert!((u - d).abs() < 1e-4 && v.abs() < 1e-4, "{u} {v}");
        // The lake's first layer runs three quarters round: along -v.
        let [u, v] = LAKE_LAYERS[0].offset(10.0);
        let d = LAKE_LAYERS[0].speed * LAYER_SPEED_UNIT * 10.0;
        assert!(u.abs() < 1e-4 || (u - 1.0).abs() < 1e-4, "{u}");
        assert!((v - (1.0 - d)).abs() < 1e-4, "{v}");
    }

    /// RENDER-01-58: each lake part's bump window comes from the lake's own 15-bit LCG, so two
    /// parts of one map (and the same part in two loads) keep their own phases; the values stay
    /// inside the 10 s window, and the LCG's constants are the engine's.
    #[test]
    fn each_lake_part_draws_its_own_bump_window() {
        let lake = |cell: (u16, u16), level: u32| Lake {
            level,
            cells: [Cell::new(cell.0, cell.1)].into_iter().collect(),
            kind: LakeKind::Water,
        };
        let a = LakeAnim::of(&lake((5, 5), 150));
        let b = LakeAnim::of(&lake((40, 90), 150));
        assert!(a.phase >= 0.0 && a.phase <= LAKE_WINDOW, "{a:?}");
        assert!(a.pause >= 0.0 && a.pause <= LAKE_WINDOW, "{a:?}");
        assert!(b.phase >= 0.0 && b.phase <= LAKE_WINDOW, "{b:?}");
        assert_ne!(a, b, "two parts of a map share one window");
        assert_eq!(
            a,
            LakeAnim::of(&lake((5, 5), 150)),
            "the window is not stable"
        );
        // The step matches the listing: (0x00BC614E - state * 0x3E39B193) >> 16, 15 bits.
        assert_eq!(
            lake_lcg_step(0x1234),
            (0x00BC_614E_u32.wrapping_sub(0x1234u32.wrapping_mul(0x3E39_B193)) >> 16) & 0x7fff
        );
        assert_eq!(lake_lcg_step(0), 0x00BC_614E_u32 >> 16);
        assert!(lake_lcg_step(0x7fff) < 0x8000);
    }
}
