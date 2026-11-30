// SPDX-License-Identifier: GPL-3.0-or-later
//! The weather's surface state (RENDER-09, ours): a wetness map and a snow cover map over the
//! terrain, one texel per 4x4 map cells ([`SURFACE_DOWN`]), simulated on the CPU four times a
//! second and uploaded for the terrain's and the objects' shaders to sample by world position.
//!
//! What the director's single wetness scalar (RENDER-03-18) cannot show, the map does: rain
//! wets the low meadow before the hill top, standing water gathers in a hollow and runs
//! downhill, snow settles on the flat ground and sheds off the slopes, and everything dries
//! after the rain stops. The grid is coarse by design (the brief's "one cell per terrain tile,
//! updated a few times per second"): measured on a 512 map, a step takes 0.63 ms and its
//! upload's packing 0.13 ms of CPU (the full one-texel-per-cell grid took 7.8 + 6.6 ms, too
//! much for a frame), and the upload is one `write_texture` per step.
//!
//! The rates follow the director's own couplings (orchestra.rs: the wetting, the drying with
//! wind and warmth, the snow's temperature gate) so the scalar and the map agree about the
//! weather's strength. This module never changes the wind; it reads the resolved speed.
//!
//! The sim itself ([`Fields`]) is plain data, so the tests run device-lessly like the crate's
//! other CPU-side rules; [`WetMaps`] adds the texture, the bind group and the upload.
//!
//! Channels per texel: `r` the wetness `0..1` (the ground's darkening and the objects' wet
//! gloss), `g` the snow cover `0..1` (the whitening on upward faces), `b` the standing water
//! share `0..1` (puddles: extra gloss on the objects), `a` unused 1.

use crate::error::{err, ErrorKind, R};
use crate::terrain::TerrainScale;
use sf_config::{self as cfg, weather};

// The wetness and snow rates are `sf_config::weather` keys (round 47): the defaults are exactly
// the numbers this module shipped with, and a `tuning.conf` may change them
// (`docs/CONFIG-REFERENCE.md`). Each `integrate` and `route` call reads them once into locals, so a
// per-texel loop never takes the lock.
//
// What stayed a constant, and why: `SURFACE_DOWN` below sizes the maps' textures and the fields'
// memory (one texel per 4x4 cells), so it is a layout decision, not a taste (`docs/MODS.md` 6.5).

/// A weather tuning value: the installed one, else its registry default.
fn tune(key: cfg::Key) -> f32 {
    cfg::f32(key)
}

/// Sim seconds one integration step covers (4 steps a second; the brief's "a few times per
/// second"). A frame's clock jump is split into as many steps as it spans, so a paused game
/// that resumes does not dump a minute of weather at once. `weather.wet_tick`.
fn wet_tick() -> f32 {
    tune(weather::WET_TICK)
}

/// Map cells per texel side of the maps (ours, RENDER-09-02's cheaper variant): one texel per
/// 4x4 cells, 5.6 world units. Measured at full resolution on a 512 map, a step took 7.8 ms
/// and its upload's packing 6.6 ms of CPU (a 14 ms hitch four times a second); at 4x4 the 128
/// side is 16 times less. **Stays a constant**: it sizes the textures and the fields' memory.
pub const SURFACE_DOWN: u32 = 4;

/// The hollowness of level ground with no depression around it (ours, round 48): the flat
/// meadow gathers a little standing water, a hollow much more, a bump none.
pub const HOLLOW_LEVEL: f32 = 0.35;
/// The depression under the neighbourhood's mean, world units, that makes a full hollow (ours).
pub const HOLLOW_DEPTH: f32 = 0.9;
/// The share of the pool's infiltration that remains on saturated ground (ours, round 48):
/// soaked soil takes little more water, so its puddles stand and shrink by evaporation.
pub const SATURATED_SOAK: f32 = 0.03;

/// The drying's constant part, as a share of the wetness's own rate at full wetness (ours,
/// polish12 render12): soaked ground dries 15 % faster than the plain relaxation, the last
/// faint dampness several times faster, and the field reaches 0 within the curve's time rather
/// than tending to it.
pub const DRY_LINEAR: f32 = 0.15;

/// A world-space cell of the maps: the sim's grid and the shaders' world-to-cell rule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// Cells per map side.
    pub side: u32,
    /// World units per texel (the engine's 1.4 per map cell times [`SURFACE_DOWN`]).
    pub cell: f32,
    /// The world position of texel 0's centre on each axis (a block of map cells is centred
    /// on its cells' mean, half a block in less half a map cell).
    pub offset: f32,
}

impl Grid {
    /// The cell coordinates of a world point (the map's origin is cell 0, 0; a point past the
    /// border clamps to the edge, so a figure beyond it reads the shore).
    pub fn cell_of(&self, x: f32, z: f32) -> [f32; 2] {
        let reach = (self.side as f32 - 1.0) * self.cell;
        [
            (x - self.offset).clamp(0.0, reach) / self.cell,
            (z - self.offset).clamp(0.0, reach) / self.cell,
        ]
    }

    /// The bilinear value of `field` (`side * side`, row-major) at a world point.
    pub fn sample(&self, field: &[f32], x: f32, z: f32) -> f32 {
        let [cx, cy] = self.cell_of(x, z);
        let side = self.side as i32;
        let bx = cx.floor().max(0.0) as i32;
        let by = cy.floor().max(0.0) as i32;
        let fx = cx - bx as f32;
        let fy = cy - by as f32;
        let at = |x: i32, y: i32| -> f32 {
            let clamped =
                x.clamp(0, side - 1) as usize + y.clamp(0, side - 1) as usize * side as usize;
            field.get(clamped).copied().unwrap_or(0.0)
        };
        let top = at(bx, by) + (at(bx + 1, by) - at(bx, by)) * fx;
        let bottom = at(bx, by + 1) + (at(bx + 1, by + 1) - at(bx, by + 1)) * fx;
        top + (bottom - top) * fy
    }
}

/// The three fields over a map's cells, and their integration. No device, no allocation after
/// [`Fields::new`].
pub struct Fields {
    grid: Grid,
    /// World height of each cell; the flow reads it.
    heights: Vec<f32>,
    /// How flat each cell is, `0..1` (1 = level): snow settles here, it sheds off slopes.
    flat: Vec<f32>,
    /// How much of a hollow each cell is, `0..1` (round 48, [`Fields::hollowness`]): the share
    /// of the rain that stands on it as a puddle, and the shaders' puddle capacity.
    hollow: Vec<f32>,
    wet: Vec<f32>,
    snow: Vec<f32>,
    pool: Vec<f32>,
    /// One flow pass's outgoing water, so a cell's give does not ride its own inflow.
    flow: Vec<f32>,
    /// Per cell, where its water runs and the share per tick ([`Fields::route`]); `u32::MAX`
    /// for a cell with no lower neighbour.
    routes: Vec<(u32, f32)>,
}

impl Fields {
    /// The fields over a map's height field (`side * side` u16 heights, row-major, one per map
    /// cell), all dry, at one texel per [`SURFACE_DOWN`]-square block of cells (the block's
    /// mean height).
    pub fn new(side: u32, heights: &[u16], scale: TerrainScale) -> R<Self> {
        let map_cells = (side as usize)
            .checked_mul(side as usize)
            .ok_or_else(|| err(ErrorKind::Limit, "map too large"))?;
        let down = SURFACE_DOWN as usize;
        let texels_side = (side as usize).div_ceil(down).max(1);
        let cells = texels_side * texels_side;
        let height_of = |x: usize, y: usize| -> f32 {
            let x = x.min(side as usize - 1);
            let y = y.min(side as usize - 1);
            // A short field reads its own last height (a map without a full last row works).
            heights
                .get((y * side as usize + x).min(map_cells.saturating_sub(1)))
                .or(heights.last())
                .map_or(0.0, |h| f32::from(*h) * scale.height_scale)
        };
        let mut block = vec![0.0f32; cells];
        for (i, slot) in block.iter_mut().enumerate() {
            let (bx, by) = (i % texels_side * down, i / texels_side * down);
            let mut sum = 0.0;
            for dy in 0..down {
                for dx in 0..down {
                    sum += height_of(bx + dx, by + dy);
                }
            }
            *slot = sum / (down * down) as f32;
        }
        let heights = block;
        let texel = scale.cell_size * SURFACE_DOWN as f32;
        let flat = Self::flatness(&heights, texels_side, texel);
        let hollow = Self::hollowness(&heights, &flat, texels_side);
        let mut fields = Fields {
            grid: Grid {
                side: texels_side as u32,
                cell: texel,
                offset: (SURFACE_DOWN as f32 - 1.0) * 0.5 * scale.cell_size,
            },
            heights,
            flat,
            hollow,
            wet: vec![0.0; cells],
            snow: vec![0.0; cells],
            pool: vec![0.0; cells],
            flow: vec![0.0; cells],
            routes: Vec::new(),
        };
        fields.route();
        Ok(fields)
    }

    /// A flat, dry test field of `side` cells at height 0 (the tests place their own relief).
    #[cfg(test)]
    fn flat_test(side: u32) -> Self {
        let cells = (side * side) as usize;
        Fields {
            grid: Grid {
                side,
                cell: 1.4,
                offset: 0.0,
            },
            heights: vec![0.0; cells],
            flat: vec![1.0; cells],
            hollow: vec![HOLLOW_LEVEL; cells],
            wet: vec![0.0; cells],
            snow: vec![0.0; cells],
            pool: vec![0.0; cells],
            flow: vec![0.0; cells],
            routes: vec![(u32::MAX, 0.0); cells],
        }
    }

    /// The grid (the shaders' world-to-cell rule).
    pub fn grid(&self) -> Grid {
        self.grid
    }

    /// How level a cell is, from the central differences the terrain mesh's normals use
    /// (`terrain.rs`'s height field normal): 1 on the flat, 0 on a cliff face. The band is the
    /// terrain shader's own snow gate (`smoothstep(0.62, 0.92, n.y)`): a slope the cover
    /// refuses there gathers none here either, so the map and the shader agree.
    fn flatness(heights: &[f32], side: usize, cell: f32) -> Vec<f32> {
        let at = |x: i32, y: i32| -> f32 {
            let c =
                x.clamp(0, side as i32 - 1) as usize + y.clamp(0, side as i32 - 1) as usize * side;
            heights.get(c).copied().unwrap_or(0.0)
        };
        (0..side * side)
            .map(|i| {
                let (x, y) = ((i % side) as i32, (i / side) as i32);
                let dx = (at(x + 1, y) - at(x - 1, y)) / (2.0 * cell);
                let dy = (at(x, y + 1) - at(x, y - 1)) / (2.0 * cell);
                let slope = (dx * dx + dy * dy).sqrt();
                let ny = 1.0 / (1.0 + slope * slope).sqrt();
                let t = ((ny - 0.62) / 0.30).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            })
            .collect()
    }

    /// How much of a hollow each cell is (round 48, ours): the level ground's baseline
    /// [`HOLLOW_LEVEL`], raised by how far the cell lies under the mean of its 5x5 neighbourhood
    /// (a depression of [`HOLLOW_DEPTH`] world units is a full hollow), lowered on a bump, and
    /// zero on a slope (times the flatness). Rain stands as puddles in proportion to it.
    fn hollowness(heights: &[f32], flat: &[f32], side: usize) -> Vec<f32> {
        let at = |x: i32, y: i32| -> f32 {
            let c =
                x.clamp(0, side as i32 - 1) as usize + y.clamp(0, side as i32 - 1) as usize * side;
            heights.get(c).copied().unwrap_or(0.0)
        };
        (0..side * side)
            .map(|i| {
                let (x, y) = ((i % side) as i32, (i / side) as i32);
                let mut sum = 0.0;
                for dy in -2..=2 {
                    for dx in -2..=2 {
                        sum += at(x + dx, y + dy);
                    }
                }
                let below = sum / 25.0 - at(x, y);
                let level = flat.get(i).copied().unwrap_or(0.0);
                ((HOLLOW_LEVEL + below / HOLLOW_DEPTH).clamp(0.0, 1.0) * level).clamp(0.0, 1.0)
            })
            .collect()
    }

    /// One integration step of `dt` sim seconds. `rain` and `snowfall` are the frame's
    /// densities `0..1` (the director's mix, the dev overrides included), `temperature` the
    /// air's degrees, `wind` the resolved speed in world units a second.
    pub fn integrate(&mut self, dt: f32, rain: f32, snowfall: f32, temperature: f32, wind: f32) {
        // The step's rates, read once (a per-texel read of the config would be a lock per cell).
        let dry_rate = tune(weather::WET_DRY_RATE);
        let pool_dry_rate = tune(weather::POOL_DRY_RATE);
        let settle_t = tune(weather::SNOW_SETTLE_T);
        let melt_rate = tune(weather::GROUND_SNOW_MELT);
        let self_melt_rate = tune(weather::SNOW_SELF_MELT);
        let fill_rate = tune(weather::WET_FILL_RATE);
        let pool_rate = tune(weather::POOL_RATE);
        let infiltrate = tune(weather::POOL_INFILTRATE);
        let accum_rate = tune(weather::GROUND_SNOW_ACCUM);
        let snow_max = tune(weather::GROUND_SNOW_MAX);
        let warm = temperature.max(0.0);
        let drying = dt * dry_rate * (1.0 + wind / 12.0) * (1.0 + warm / 20.0);
        let evaporating = dt * pool_dry_rate * (1.0 + wind / 12.0) * (1.0 + warm / 20.0);
        // Snow settles only under the temperature gate (the director's rule); rain melts the
        // cover twice as fast as the thaw alone (the director's `rain_melt`).
        // The cover thaws only above freezing (the director's rule), never while it settles.
        let settling = snowfall > 0.002 && temperature < settle_t;
        let melt = if settling || temperature <= 0.0 {
            0.0
        } else {
            dt * melt_rate * (1.0 + warm / 4.0) * (1.0 + if rain > 0.05 { 1.0 } else { 0.0 })
        };
        // Round 44: the cover melts **on its own** once the snowfall stops, even in cold air
        // (the owner's "a light cover that melts in the same way"): a slow thaw of
        // `weather.snow_self_melt` a second, faster as the air warms. Without it a snowbound map
        // (a base temperature under freezing) kept its cover forever, since the
        // temperature-gated thaw above never opens there.
        let self_melt = if settling {
            0.0
        } else {
            dt * self_melt_rate * (1.0 + warm / 8.0)
        };
        for ((((wet, pool), snow), flat), hollow) in self
            .wet
            .iter_mut()
            .zip(self.pool.iter_mut())
            .zip(self.snow.iter_mut())
            .zip(&self.flat)
            .zip(&self.hollow)
        {
            // Rain soaks the ground and gathers standing water on it, in proportion to how
            // much of a hollow the cell is (round 48: a bump sheds, a hollow collects).
            // Water only stands once the soil is soaked (round 48: puddles come a while into
            // the rain, not with its first drops).
            let soaked = ((*wet - 0.35) / 0.55).clamp(0.0, 1.0);
            let soaked = soaked * soaked * (3.0 - 2.0 * soaked);
            *wet += dt * fill_rate * rain * (1.0 - *wet * 0.5);
            *pool += dt * pool_rate * rain * (0.05 + 0.6 * hollow) * soaked;
            // The pool soaks in while the ground can take it (round 48: saturated ground
            // holds its puddles, which then shrink by evaporation over a minute or two
            // instead of vanishing within seconds); the wetness it brings wets the ground.
            let thirst = (1.0 - *wet).clamp(0.0, 1.0);
            let soak =
                *pool * infiltrate * (SATURATED_SOAK + (1.0 - SATURATED_SOAK) * thirst * thirst);
            *pool -= soak;
            *wet += soak * 0.5;
            // Snow settles on the flat ground and thaws; the melt wets the ground (slush).
            if settling {
                *snow += dt * accum_rate * snowfall * flat;
            }
            if melt > 0.0 && *snow > 0.0 {
                let gone = melt.min(*snow);
                *snow -= gone;
                *wet += gone * 0.6;
            }
            if self_melt > 0.0 && *snow > 0.0 {
                let gone = self_melt.min(*snow);
                *snow -= gone;
                *wet += gone * 0.4;
            }
            // The drying: everything relaxes towards the dry state. The wetness also loses a
            // fixed share (polish12 render12, [`DRY_LINEAR`]), so the field reaches dry in a
            // finite time instead of leaving a long faint tail that the objects drew as wet.
            *wet = (*wet * (1.0 - drying) - drying * DRY_LINEAR).clamp(0.0, 1.0);
            *pool = (*pool * (1.0 - evaporating)).clamp(0.0, 1.0);
            *snow = snow.clamp(0.0, snow_max);
        }
        self.flow_downhill();
    }

    /// Where each cell's standing water runs (RENDER-09-02): its lowest lower 4-neighbour (a
    /// step under `weather.flow_flat` is level) and the share of its pool that goes there per
    /// tick, `weather.flow_share` scaled up on a steeper step. The heights never change, so the
    /// routes are worked out once.
    fn route(&mut self) {
        let side = self.grid.side as usize;
        let flow_flat = tune(weather::FLOW_FLAT);
        let flow_share = tune(weather::FLOW_SHARE);
        let height = |x: usize, y: usize| self.heights.get(y * side + x).copied();
        self.routes = (0..side * side)
            .map(|i| {
                let (x, y) = (i % side, i / side);
                let here = height(x, y).unwrap_or(0.0);
                let neighbours = [
                    x.checked_sub(1).map(|nx| (nx, y)),
                    (x + 1 < side).then_some((x + 1, y)),
                    y.checked_sub(1).map(|ny| (x, ny)),
                    (y + 1 < side).then_some((x, y + 1)),
                ];
                let mut best: Option<(usize, f32)> = None;
                for (nx, ny) in neighbours.into_iter().flatten() {
                    let Some(h) = height(nx, ny) else { continue };
                    if here - h > flow_flat && best.is_none_or(|(_, bh)| h < bh) {
                        best = Some((ny * side + nx, h));
                    }
                }
                best.map_or((u32::MAX, 0.0), |(j, h)| {
                    let drop = ((here - h) / self.grid.cell).clamp(0.0, 1.0);
                    (j as u32, flow_share * (0.35 + 0.65 * drop))
                })
            })
            .collect();
    }

    /// One flow pass: each cell sends its route's share of its pool downhill (the brief's
    /// "flowing a little downhill"). One pass a step keeps the water crawling: a hollow fills
    /// over seconds, a slope sheds it cell by cell. The shares are taken from the pools as
    /// they stood before the pass, so a cell's give never rides its own inflow.
    fn flow_downhill(&mut self) {
        self.flow.copy_from_slice(&self.pool);
        for (&give, &(to, share)) in self.flow.iter().zip(&self.routes) {
            if give < 1e-3 || to == u32::MAX {
                continue;
            }
            let moved = give * share;
            if let Some(target) = self.pool.get_mut(to as usize) {
                *target += moved;
            }
        }
        for ((pool, &give), &(to, share)) in self.pool.iter_mut().zip(&self.flow).zip(&self.routes)
        {
            if give >= 1e-3 && to != u32::MAX {
                *pool -= give * share;
            }
        }
    }

    /// The wetness at a world point (the tests and the probes read the fields without a device).
    pub fn wetness_at(&self, x: f32, z: f32) -> f32 {
        self.grid.sample(&self.wet, x, z)
    }

    /// The snow cover at a world point.
    pub fn snow_at(&self, x: f32, z: f32) -> f32 {
        self.grid.sample(&self.snow, x, z)
    }

    /// The snow cover's mean over the whole map (the scenario log's `weather` row).
    pub fn snow_mean(&self) -> f32 {
        let sum: f32 = self.snow.iter().copied().sum();
        sum / self.snow.len().max(1) as f32
    }

    /// The wetness's mean over the whole map (the scenario log's `weather` row).
    pub fn wet_mean(&self) -> f32 {
        let sum: f32 = self.wet.iter().copied().sum();
        sum / self.wet.len().max(1) as f32
    }

    /// The standing water over the whole map: the largest cell's and the share of cells holding
    /// more than a tenth (the `weather` row's puddle reading, RENDER-09-02).
    pub fn pool_stats(&self) -> (f32, f32) {
        let max = self.pool.iter().copied().fold(0.0f32, f32::max);
        let held = self.pool.iter().filter(|p| **p > 0.1).count();
        (max, held as f32 / self.pool.len().max(1) as f32)
    }

    /// The standing water at a world point.
    pub fn pool_at(&self, x: f32, z: f32) -> f32 {
        self.grid.sample(&self.pool, x, z)
    }

    /// The texels of one upload: per cell, `wet, snow, pool, 1` as half floats, written into
    /// `out` (resized once, then reused).
    fn texels_into(&self, out: &mut Vec<u8>) {
        out.clear();
        out.reserve(self.wet.len() * 8);
        // The alpha carries the cell's hollowness as `0.5 + 0.5 * hollow` (round 48): at least
        // 0.5, so the shader's "a map is here" test (alpha over 0.25) holds everywhere.
        for (((wet, snow), pool), hollow) in self
            .wet
            .iter()
            .zip(&self.snow)
            .zip(&self.pool)
            .zip(&self.hollow)
        {
            out.extend_from_slice(&halfs([*wet, *snow, *pool, 0.5 + 0.5 * hollow]));
        }
    }
}

/// The fields on the device: the Rgba16Float texture and its sampler, which the object and
/// terrain pipelines sample through their shared `group(2)` (bindings 4 and 5,
/// [`crate::shaders::COMMON_WGSL`]'s `surface_weather`), plus the step cadence. A scene without
/// a terrain gets a 1x1 dry map, which the shader reads as "no map".
pub struct WetMaps {
    fields: Option<Fields>,
    /// The sim second the last step ended at.
    last: Option<f32>,
    /// Sim seconds owed but not yet stepped (a frame's jump accumulates until a tick's worth).
    owed: f32,
    /// Set by a step, cleared by the upload: [`WetMaps::advance`] runs in the renderer's
    /// `&mut` clock call, the upload in its `&self` render.
    dirty: std::sync::atomic::AtomicBool,
    /// The upload's bytes, reused (the upload runs in the `&self` render).
    staging: std::sync::Mutex<Vec<u8>>,
    texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
}

impl WetMaps {
    /// The maps over a scene's terrain (`side * side` u16 heights at the engine's scale), or
    /// the 1x1 dry map when there is none.
    pub fn new(device: &wgpu::Device, terrain: Option<(u32, &[u16])>) -> Self {
        let fields = terrain.and_then(|(side, heights)| {
            (side >= 2)
                .then(|| Fields::new(side, heights, TerrainScale::ENGINE).ok())
                .flatten()
        });
        let side = fields.as_ref().map_or(1, |f| f.grid.side);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render weather maps"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render weather maps sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        WetMaps {
            fields,
            last: None,
            owed: 0.0,
            // The first render uploads the dry state (a fresh texture's content is zero, but
            // the alpha channel the shader reads as "a map is here" must be written).
            dirty: std::sync::atomic::AtomicBool::new(true),
            staging: std::sync::Mutex::new(Vec::new()),
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            texture,
            sampler,
        }
    }

    /// Whether a real map exists (a terrain was there to build it on).
    pub fn present(&self) -> bool {
        self.fields.is_some()
    }

    /// Advance the fields to the sim second `now`, `weather.wet_tick` at a time. A frozen clock (a
    /// paused game) steps nothing; a long jump (a load) steps nothing either, and an ordinary
    /// frame's owed time is capped at four ticks so a hitch never dumps weather at once.
    pub fn advance(&mut self, now: f32, rain: f32, snowfall: f32, temperature: f32, wind: f32) {
        let tick = wet_tick();
        let dt = match self.last {
            Some(last) if now > last && now - last <= 120.0 => now - last,
            _ => 0.0,
        };
        self.last = Some(now);
        let Some(fields) = self.fields.as_mut() else {
            return;
        };
        if dt > 0.0 {
            self.owed = (self.owed + dt).min(tick * 4.0);
        }
        let mut stepped = false;
        while self.owed >= tick {
            self.owed -= tick;
            fields.integrate(tick, rain, snowfall, temperature, wind);
            stepped = true;
        }
        if stepped {
            self.dirty.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Upload the fields when a step changed them since the last upload (one `write_texture`
    /// of `side * side * 8` bytes, a few times a second).
    pub fn upload(&self, queue: &wgpu::Queue) {
        if !self.dirty.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let mut bytes = self
            .staging
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let side = match &self.fields {
            Some(f) => {
                f.texels_into(&mut bytes);
                f.grid.side
            }
            // The 1x1 "no map" texel: alpha 0 tells the shader to fall back to the scalar.
            None => {
                bytes.clear();
                bytes.extend_from_slice(&halfs([0.0; 4]));
                1
            }
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(side * 8),
                rows_per_image: Some(side),
            },
            wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
        );
    }

    /// The fields (the probes read them without a device).
    pub fn fields(&self) -> Option<&Fields> {
        self.fields.as_ref()
    }
}

/// f32x4 to the texture's half floats, little-endian (a private encoder: a `half`/`f16`
/// dependency is not worth four values a texel).
fn halfs(values: [f32; 4]) -> [u8; 8] {
    let [a, b, c, d] = values.map(|v| half_bits(v).to_le_bytes());
    [a[0], a[1], b[0], b[1], c[0], c[1], d[0], d[1]]
}

/// The IEEE-754 binary16 bits of a finite value (out of range saturates, NaN is zero: the
/// fields are bounded, a stray NaN must not poison the map).
fn half_bits(v: f32) -> u16 {
    let v = if v.is_finite() { v } else { 0.0 };
    let v = v.clamp(-65504.0, 65504.0);
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let magnitude = bits & 0x7fff_ffff;
    if magnitude >= 0x4780_0000 {
        // Overflows f16: saturate to the largest finite.
        return sign | 0x7bff;
    }
    if magnitude < 0x3880_0000 {
        // Subnormal or zero: the 24-bit mantissa (implicit bit in) shifted to f16's ten.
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const CELL: f32 = 1.4;

    /// A dry map, integrated without weather, stays dry.
    #[test]
    fn a_dry_map_stays_dry() {
        let mut f = Fields::flat_test(8);
        for _ in 0..200 {
            f.integrate(wet_tick(), 0.0, 0.0, 12.0, 6.0);
        }
        assert!(f.wet.iter().all(|w| *w < 1e-4));
        assert!(f.snow.iter().all(|s| *s < 1e-4));
        assert!(f.pool.iter().all(|p| *p < 1e-4));
    }

    /// Full rain soaks the map over about twenty seconds, pools gather, and everything dries
    /// (and evaporates) after the rain stops.
    #[test]
    fn rain_soaks_and_the_ground_dries() {
        let mut f = Fields::flat_test(8);
        for _ in 0..80 {
            f.integrate(wet_tick(), 1.0, 0.0, 12.0, 6.0);
        }
        let centre = 4.5 * CELL;
        let soaked = f.wetness_at(centre, centre);
        assert!(soaked > 0.6, "soaked to {soaked}");
        assert!(f.pool_at(centre, centre) > 0.01, "pools gather");
        for _ in 0..900 {
            f.integrate(wet_tick(), 0.0, 0.0, 12.0, 6.0);
        }
        let dried = f.wetness_at(centre, centre);
        assert!(dried < soaked * 0.2, "dried to {dried}");
        assert!(f.pool_at(centre, centre) < 0.01, "the pool evaporates");
    }

    /// polish12 render12 (owner 11-25: "the wet look ... does not disappear when the rest is
    /// already drying"): a soaked field reaches exactly dry in a finite time (the constant
    /// drying share), not a faint tail the objects kept drawing for twenty minutes.
    #[test]
    fn a_soaked_field_dries_out_completely() {
        let mut f = Fields::flat_test(8);
        for _ in 0..400 {
            f.integrate(wet_tick(), 1.0, 0.0, 12.0, 6.0);
        }
        let centre = 4.5 * CELL;
        assert!(f.wetness_at(centre, centre) > 0.8);
        // Six minutes after the rain (the old relaxation still held ~0.03 at twenty).
        for _ in 0..(6 * 60 * 4) {
            f.integrate(wet_tick(), 0.0, 0.0, 12.0, 6.0);
        }
        assert_eq!(f.wetness_at(centre, centre), 0.0, "dry, not nearly dry");
    }

    /// A hollow gathers the water its slope sheds: after a rain the low cell's pool is deeper
    /// than the high cell's, and the water that ran there wet it further.
    #[test]
    fn the_pool_runs_downhill() {
        let side = 8usize;
        let mut f = Fields::flat_test(side as u32);
        // A ramp: column 0 high, column 7 low.
        for y in 0..side {
            for x in 0..side {
                f.heights[y * side + x] = (side - x) as f32;
            }
        }
        f.route();
        for _ in 0..200 {
            f.integrate(wet_tick(), 1.0, 0.0, 12.0, 6.0);
        }
        let centre = (side as f32 / 2.0) * CELL;
        let top = f.pool_at(0.5 * CELL, centre);
        let bottom = f.pool_at((side as f32 - 0.5) * CELL, centre);
        assert!(
            bottom > top * 1.5,
            "the low cell holds {bottom}, the high one {top}"
        );
        let top_wet = f.wetness_at(0.5 * CELL, centre);
        let bottom_wet = f.wetness_at((side as f32 - 0.5) * CELL, centre);
        assert!(bottom_wet >= top_wet, "{bottom_wet} vs {top_wet}");
    }

    /// Round 48: saturated ground keeps its puddles after the rain stops; they shrink over
    /// tens of seconds (evaporation), not within a few seconds (the old infiltration took 16 %
    /// a tick whatever the soil held), and they are gone within a few minutes.
    #[test]
    fn puddles_outlast_the_rain_and_shrink_gradually() {
        let mut f = Fields::flat_test(8);
        let centre = 4.5 * CELL;
        // Twenty seconds in: the soil is still soaking, no water stands yet.
        for _ in 0..80 {
            f.integrate(wet_tick(), 1.0, 0.0, 12.0, 6.0);
        }
        let early = f.pool_at(centre, centre);
        assert!(early < 0.15, "puddles wait for the soaked soil: {early}");
        for _ in 0..400 {
            f.integrate(wet_tick(), 1.0, 0.0, 12.0, 6.0);
        }
        let full = f.pool_at(centre, centre);
        assert!(full > 0.4, "two minutes of heavy rain stand water: {full}");
        // Ten seconds after the rain: most of the water still stands.
        for _ in 0..40 {
            f.integrate(wet_tick(), 0.0, 0.0, 12.0, 6.0);
        }
        let after_10s = f.pool_at(centre, centre);
        assert!(after_10s > full * 0.5, "{after_10s} of {full} after 10 s");
        // A minute on it has shrunk clearly but not vanished.
        for _ in 0..200 {
            f.integrate(wet_tick(), 0.0, 0.0, 12.0, 6.0);
        }
        let after_60s = f.pool_at(centre, centre);
        assert!(
            after_60s < after_10s * 0.6 && after_60s > 0.005,
            "{after_60s} after 60 s (10 s: {after_10s})"
        );
    }

    /// Round 48: a hollow collects standing water, a bump sheds it - the hollowness comes from
    /// the terrain's own heights (the 5x5 neighbourhood's mean).
    #[test]
    fn a_hollow_holds_more_water_than_a_bump() {
        let side = 32u32;
        // A level field at 400 with a dip (200) on the block of cells 8..12 and a bump (600) on 20..24 (whole texels).
        let heights: Vec<u16> = (0..side * side)
            .map(|i| {
                let (x, y) = (i % side, i / side);
                if (8..12).contains(&x) && (8..12).contains(&y) {
                    200
                } else if (20..24).contains(&x) && (20..24).contains(&y) {
                    600
                } else {
                    400
                }
            })
            .collect();
        let mut f = Fields::new(side, &heights, TerrainScale::ENGINE).unwrap();
        let world = |c: f32| c * 1.4;
        let hollow = |f: &Fields, x: f32, y: f32| f.grid.sample(&f.hollow, world(x), world(y));
        assert!(
            hollow(&f, 9.5, 9.5) > HOLLOW_LEVEL + 0.2,
            "the dip is a hollow"
        );
        assert!(
            hollow(&f, 21.5, 21.5) < HOLLOW_LEVEL - 0.2,
            "the bump is not"
        );
        for _ in 0..400 {
            f.integrate(wet_tick(), 1.0, 0.0, 12.0, 6.0);
        }
        let dip = f.pool_at(world(9.5), world(9.5));
        let bump = f.pool_at(world(21.5), world(21.5));
        assert!(dip > bump * 1.5, "the dip holds {dip}, the bump {bump}");
    }

    /// Snow settles on the flat and sheds the slope; it thaws with warmth and wets the ground
    /// as it goes.
    #[test]
    fn snow_settles_on_the_flat_sheds_slopes_and_melts() {
        let side = 8usize;
        let mut f = Fields::flat_test(side as u32);
        // Columns 0..3 flat, 4..7 steep (a slope of 1 drops the normal to 0.707: the shader's
        // gate smoothstep(0.62, 0.92, n.y) reads it as partial; give a real cliff at 2.0).
        for y in 0..side {
            for x in 0..side {
                f.flat[y * side + x] = if x < 4 { 1.0 } else { 0.0 };
            }
        }
        for _ in 0..200 {
            f.integrate(wet_tick(), 0.0, 1.0, -4.0, 6.0);
        }
        let flat = f.snow_at(2.0 * CELL, 2.0 * CELL);
        let slope = f.snow_at(6.0 * CELL, 2.0 * CELL);
        assert!(flat > 0.4, "the flat holds {flat}");
        assert!(slope < 0.01, "the slope sheds ({slope})");
        // The melt wets the ground (slush) while it runs. Round 44 read a trace left 100 s on;
        // since polish12 (`DRY_LINEAR`) the field dries out completely, so the wetting is read
        // during the thaw, where the dry slope next to it stays dry.
        let mut slush: f32 = 0.0;
        for _ in 0..400 {
            f.integrate(wet_tick(), 0.0, 0.0, 14.0, 6.0);
            slush = slush.max(f.wetness_at(2.0 * CELL, 2.0 * CELL));
            assert_eq!(
                f.wetness_at(6.0 * CELL, 2.0 * CELL),
                0.0,
                "no snow, no slush"
            );
        }
        let thawed = f.snow_at(2.0 * CELL, 2.0 * CELL);
        assert!(thawed < flat * 0.1, "thawed to {thawed}");
        assert!(slush > 1e-3, "the melt wets ({slush})");
    }

    /// Snow ignores a warm rain-less map (the director's temperature gate), a frozen cover does
    /// not thaw, and rain melts a thawing cover faster than the thaw alone.
    #[test]
    fn the_temperature_gates_the_cover_and_the_rain_melts_it() {
        let mut warm = Fields::flat_test(8);
        for _ in 0..200 {
            warm.integrate(wet_tick(), 0.0, 1.0, 14.0, 6.0);
        }
        assert!(
            warm.snow.iter().all(|s| *s < 1e-3),
            "no cover in the warm air"
        );

        let cold = |rain: f32| {
            let mut f = Fields::flat_test(8);
            for _ in 0..60 {
                f.integrate(wet_tick(), 0.0, 1.0, -4.0, 6.0);
            }
            let grown = f.snow[20];
            // The thaw just above freezing, with or without rain on the cover: a short window,
            // so round 44's own melt (weather.snow_self_melt, which runs whenever the snow has stopped)
            // does not swamp the rain's extra.
            for _ in 0..20 {
                f.integrate(wet_tick(), rain, 0.0, 2.0, 6.0);
            }
            (grown, f.snow[20])
        };
        let (grown, thaw) = cold(0.0);
        let (_, rained) = cold(1.0);
        assert!(grown > 0.1, "{grown}");
        assert!(thaw < grown, "the thaw takes some: {thaw} vs {grown}");
        assert!(rained < thaw, "rain melts faster: {rained} vs {thaw}");
        let mut frozen = Fields::flat_test(8);
        for _ in 0..120 {
            frozen.integrate(wet_tick(), 0.0, 1.0, -4.0, 6.0);
        }
        let kept = frozen.snow[20];
        // Snow keeps falling: the cover holds at its cap (the self-melt of round 44 never
        // opens while it settles).
        for _ in 0..200 {
            frozen.integrate(wet_tick(), 0.0, 1.0, -4.0, 6.0);
        }
        assert!(frozen.snow[20] >= kept, "a cover under snow stays");
    }

    /// Round 44: a cover melts on its own once the snow stops, even in freezing air (a
    /// snowbound map's base is under freezing, so the temperature-gated thaw never opens).
    #[test]
    fn a_cover_melts_on_its_own_after_the_snow_stops() {
        let mut f = Fields::flat_test(8);
        for _ in 0..120 {
            f.integrate(wet_tick(), 0.0, 1.0, -4.0, 6.0);
        }
        let grown = f.snow[20];
        assert!(grown > 0.1, "{grown}");
        // The snow stops; the air stays below freezing.
        for _ in 0..240 {
            f.integrate(wet_tick(), 0.0, 0.0, -4.0, 6.0);
        }
        let left = f.snow[20];
        assert!(
            left < grown * 0.5,
            "the cover melts on its own: {left} of {grown}"
        );
        assert!(f.wet[20] > 0.0, "the melt wets the ground");
    }

    /// The step size barely matters: four ticks soak the ground as one step of their sum does
    /// (within the relaxation's tolerance), so a frame's hitch that steps several ticks at once
    /// draws the same weather.
    #[test]
    fn the_ticks_add_up_like_one_step() {
        let mut one = Fields::flat_test(8);
        one.integrate(wet_tick() * 4.0, 1.0, 0.0, 12.0, 6.0);
        let mut four = Fields::flat_test(8);
        for _ in 0..4 {
            four.integrate(wet_tick(), 1.0, 0.0, 12.0, 6.0);
        }
        assert!((one.wetness_at(0.0, 0.0) - four.wetness_at(0.0, 0.0)).abs() < 0.02);
    }

    /// The grid's world-to-cell rule: the origin is cell 0, a point past the border clamps to
    /// the edge, and the bilinear sample interpolates.
    #[test]
    fn the_grid_maps_world_to_cells() {
        let grid = Grid {
            side: 8,
            cell: CELL,
            offset: 0.0,
        };
        assert_eq!(grid.cell_of(0.0, 0.0), [0.0, 0.0]);
        assert_eq!(grid.cell_of(2.0 * CELL, 3.0 * CELL), [2.0, 3.0]);
        // Far past the border: clamped, never an out-of-bounds cell.
        let [cx, cy] = grid.cell_of(1000.0, -1000.0);
        assert!((cx - 7.0).abs() < 1e-3, "{cx}");
        assert_eq!(cy, 0.0);
        let field: Vec<f32> = (0..64)
            .map(|i| if i % 8 == 0 { 1.0 } else { 0.0 })
            .collect();
        let at_border = grid.sample(&field, 0.0, 0.0);
        assert!((at_border - 1.0).abs() < 1e-5, "{at_border}");
        let between = grid.sample(&field, 0.5 * CELL, 0.0);
        assert!(
            between > 0.4 && between < 0.6,
            "bilinear between cells: {between}"
        );
    }

    /// The half encoder round-trips the field's values within f16's precision; overflow
    /// saturates and a NaN poisons nothing.
    #[test]
    fn the_half_encoder_round_trips() {
        for v in [0.0, 0.25, 0.45, 0.62, 1.0] {
            let bits = halfs([v, 0.0, 0.0, 1.0]);
            let back = f16_to_f32(u16::from_le_bytes([bits[0], bits[1]]));
            assert!((back - v).abs() < 0.001, "{v} -> {back}");
        }
        assert_eq!(
            half_bits(100_000.0),
            0x7bff,
            "saturates to the largest finite"
        );
        assert_eq!(half_bits(f32::NAN), 0, "a NaN poisons nothing");
        assert_eq!(half_bits(-0.25) & 0x8000, 0x8000, "the sign survives");
    }

    /// A map is one texel per SURFACE_DOWN-square block of cells, at the block's mean height,
    /// and the world-to-texel rule puts a block's texel at its cells' centre.
    #[test]
    fn a_map_is_one_texel_per_block() {
        let side = 8u32;
        // The left half low (0), the right half high (400 units = 4 world units).
        let heights: Vec<u16> = (0..side * side)
            .map(|i| if i % side < 4 { 0 } else { 400 })
            .collect();
        let f = Fields::new(side, &heights, TerrainScale::ENGINE).unwrap();
        assert_eq!(f.grid.side, 2);
        assert!((f.grid.cell - 5.6).abs() < 1e-5);
        assert_eq!(f.heights, vec![0.0, 4.0, 0.0, 4.0]);
        // Texel 0's centre is the first block's cell centre: map cells 0..3 at 1.4 apart.
        assert!((f.grid.offset - 2.1).abs() < 1e-5);
        assert_eq!(f.grid.cell_of(2.1, 2.1), [0.0, 0.0]);
        assert_eq!(f.grid.cell_of(2.1 + 5.6, 2.1), [1.0, 0.0]);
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
