// SPDX-License-Identifier: GPL-3.0-or-later
//! Fluid water (RENDER-01-15; the model is ours, the inputs the data's where they exist).
//!
//! The original draws its water as a flat plane with two scrolling bump layers (RENDER-01-13).
//! Ours is a moving surface, simulated on the GPU every frame and drawn with real geometry:
//!
//! * **The open sea** is a spectral ocean: two periodic tiles ([`CASCADE_TILES`]) each summing
//!   [`WAVES_PER_CASCADE`] Gerstner waves drawn from a wind spectrum ([`ocean_spectrum`]), with
//!   horizontal (choppy) displacement and the surface's Jacobian, where it folds, as foam.
//! * **The shore** takes a breaking wave train that runs up the distance field to the nearest
//!   dry ground ([`WaterField`]), the swell weakening as the water shallows.
//! * **Lakes and the sea near the camera** carry a height-field wave simulation (the damped wave
//!   equation, speed `sqrt(g depth)` capped at [`RIPPLE_SPEED`]) on a window that follows the
//!   camera's focus ([`SimWindow`]): ripples propagate, reflect off the terrain (any texel whose
//!   ground stands above its water level is a wall) and die in the shallows. Figures standing
//!   in water push it as they move ([`Interaction`]), and [`Splash`]es (an impact, a fall) kick
//!   it once.
//! * **The surface mesh**: the sea is one camera-following grid whose spacing grows
//!   exponentially past a uniform core ([`SeaGrid`]), so its density follows the distance; the
//!   lakes keep their cells, each cut into [`LAKE_SUBDIVISION`]² quads (`crate::water`).
//!
//! The wind blows the way the weather's cloud layer drifts (`WeatherCloudLayer(..., 1.2, 0.25,
//! 0.2)`, `crate::environment::CLOUD_LAYER`): direction 0.25 turns, its speed scaling the wind
//! ([`Wind::from_cloud_layer`]). The map's water data (chunk `0x28`: position, depth, kind) has
//! no flow, so the lakes have no current.
//!
//! The GPU side is [`gpu::FluidGpu`]; the shaders are in [`wgsl`].

pub mod gpu;
pub mod wgsl;

use crate::math::{smoothstep, Vec3};
use crate::scene::{Mesh, Scene, Shading, Vertex, WaterBody};
use crate::std_camera::{CELL_SIZE, HEIGHT_UNIT};

/// Gravity, m/s².
pub const GRAVITY: f32 = 9.81;
/// The two ocean tiles' sizes in world units (ours: not multiples of each other, so their
/// repeats do not line up).
pub const CASCADE_TILES: [f32; 2] = [173.0, 23.7];
/// The wavelength bands of the two tiles, world units (`[shortest, longest]`).
pub const CASCADE_BANDS: [[f32; 2]; 2] = [[5.5, 160.0], [0.7, 5.5]];
/// Gerstner waves summed per tile.
pub const WAVES_PER_CASCADE: usize = 64;
/// Texels per side of an ocean tile.
pub const OCEAN_TEXELS: u32 = 256;
/// The open sea's significant wave height at full wind, world units (ours). Round 36 reverses
/// round 35: the owner's "the ocean must be more active, with larger waves" - the earlier lane
/// was told to still the water *in bounds* and instead stilled the surrounding ocean. Raised
/// from RENDER-01-23's calm 0.3 towards fluid-l4's storm 0.85: 0.55 gives visibly larger swell
/// without the storm look (a fully developed sea at 6 m/s is about 0.8).
pub const SEA_WAVE_HEIGHT: f32 = 0.55;
/// The horizontal displacement factor of the Gerstner waves (ours: crests sharpen a little; a
/// calm sea does not fold). Raised with [`SEA_WAVE_HEIGHT`] so the larger swell also sharpens.
pub const CHOPPINESS: f32 = 0.5;
/// How much of the short-wave tile a lake carries (ours: `Lake.Water:SetWaves` gives the lakes
/// an amplitude where the ocean has none; the share is ours). Round 36 raises it from
/// RENDER-01-23's 0.1 so the map water carries more of the surface distortion art the owner
/// asked for (finding 1: "more artistic distortion on the water on the map, similar to the
/// moderate far-ocean view, not intense"). The lake's own `SetWaves` amplitude and speed stay
/// the data's; only this share of the ocean's fine tile grows. Round 37: 0.2 -> 0.15,
/// owner-set.
pub const LAKE_CHOP: f32 = 0.15;

/// The wind ripple train's frequency against the data's `Lake.Water:SetWaves` density (ours,
/// the owner's round-33 finding: the wind ripples run "around 1/4 of the frequency"). The
/// train's crests therefore run four times longer (25 units at the data's density 1.0) and the
/// surface reads as a train travelling down the wind instead of a pulsing chop; the amplitude
/// and the phase speed stay the data's.
pub const WIND_RIPPLE_FREQUENCY: f32 = 0.25;

/// How far from the eye the mirror's weight reaches, world units: `mirror_weight` in the shader
/// fades it to zero from 700 to 2200 units (`1 - smoothstep(700, 2200, distance)`), so water
/// farther out than this shows the sky cube alone. The mirror pass leaves that water out of its
/// rectangle and skips the pass when all of it is that far (PERF-01-WATER-16).
pub const MIRROR_REACH: f32 = 2200.0;

/// The topdown mini ripples' greatest slope: their two travelling pairs' amplitudes times their
/// wave numbers (`mini_ripples` in the shader: `0.012 * TAU / 2.6` and `0.008 * TAU / 4.1`, each
/// along a unit direction). Read by the mirror lookup's bound
/// ([`gpu::mirror_slope_bound`], PERF-01-WATER-16); a test holds it to the shader's own text.
// Pinned to the shader's constants on purpose: the shader's `TAU` is its own 6.2831853.
#[allow(clippy::approx_constant)]
pub const MINI_RIPPLE_SLOPE: f32 = 0.012 * 6.2831853 / 2.6 + 0.008 * 6.2831853 / 4.1;

/// The second train's speed against the first, the irrational ratio that keeps the two waves'
/// pattern from ever lining up into a visible loop (ours, RENDER-01-23). It multiplies the
/// phase on the CPU now, where each phase wraps at its own full turn (the owner's round-33
/// clock finding: wrapping the shared phase before the ratio jumped the second wave's crest
/// every 10 s and the surface visibly reset).
// Pinned to six decimals on purpose: the golden ratio's exact value would move the wave pattern.
#[allow(clippy::approx_constant)]
pub const WIND_TRAIN_SPEED_RATIO: f64 = 1.618034;

/// How much further out the on-map water keeps its high-quality look than the sea's distance
/// bands (ours, the owner's round-33 finding: "2-3x the current distance"; 2.5 is the middle).
/// The sea keeps its own bands (the water2 call). A lake's detail layers hold to 75..750 units
/// from the eye and its caustics to 150..400 (the sea's 30..300 and 60..160 scaled by this),
/// the same 1:10 band shape, so no step shows as the zoom crosses.
pub const LAKE_QUALITY_REACH: f32 = 2.5;

/// Texels per side of the ripple simulation's window.
pub const SIM_TEXELS: u32 = 512;
/// The ripple simulation's texel, world units (the window is 128 units wide).
pub const SIM_TEXEL: f32 = 0.25;
/// The simulation's fixed step, seconds.
pub const SIM_STEP: f32 = 1.0 / 120.0;
/// Most simulation steps one frame runs (a longer frame drops the rest of its time).
pub const SIM_MAX_STEPS: u32 = 12;
/// The fastest a ripple travels, world units per second (shallow water is slower:
/// `sqrt(g depth)`; ours: a figure walking faster than this draws a V behind it).
pub const RIPPLE_SPEED: f32 = 1.2;
/// Most disturbances (figures and splashes) one frame applies.
pub const MAX_DISTURBANCES: usize = 64;

/// The shore's breaking waves: amplitude (world units), wavelength, speed (units per second).
/// Ours; RENDER-01-23 calms them from fluid-l4's 0.32 / 2.4.
pub const SHORE_WAVE: [f32; 3] = [0.24, 9.0, 1.8];
/// The lakes' shore waves are this share of the sea's, at a third of the wavelength.
pub const LAKE_SHORE_SHARE: f32 = 0.16;
/// How far from the shore the distance field reaches, world units.
pub const SHORE_REACH: f32 = 60.0;

/// Each lake cell is cut into this many quads per side, so the ripples move real geometry.
pub const LAKE_SUBDIVISION: u16 = 4;

/// What the environment director hands the water each frame (RENDER-03-18, ours): the resolved
/// wind (the train's direction, the shader's wind row) and the factors the wind's strength
/// scales the surface by. [`WaterDrive::shipped`] is the water before the director: the shipped
/// layer's wind (or the scenario's override) and every factor 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterDrive {
    pub wind: Wind,
    /// The sea's swell height over the calm look's (`sea_swell()`).
    pub sea_state: f32,
    /// The lakes' fine chop over [`LAKE_CHOP`].
    pub lake_chop: f32,
    /// The wind train's amplitude over `Lake.Water:SetWaves`'.
    pub train: f32,
    /// The mirror's distortion over the shipped `REFLECTION_DISTORTION` (calm water mirrors).
    pub mirror: f32,
    /// Whether the baked swell turns to the resolved wind (Modern, round 39 I7): the spectrum
    /// is solved once at the build for the shipped layer's wind, so a wind of another
    /// direction used to run its train and ripples across a swell that still ran the old way
    /// (the checker pattern). Aligned, the one spectrum's tiles are read in the wind's frame:
    /// swell, train and ripples share one direction. `false` (Original) reads them as baked.
    pub aligned: bool,
    /// The fine detail maps' strength over the shipped one (calm water: a near-clean mirror).
    pub detail: f32,
    /// The topdown mini ripples' strength over the shipped one.
    pub mini: f32,
}

impl WaterDrive {
    /// The water before the director (and the `Original` coupling's): the one wind, factors 1.
    pub fn shipped() -> Self {
        WaterDrive {
            wind: crate::environment::wind(),
            sea_state: 1.0,
            lake_chop: 1.0,
            train: 1.0,
            mirror: 1.0,
            aligned: false,
            detail: 1.0,
            mini: 1.0,
        }
    }
}

/// The rotation (cosine, sine) that takes the wind the ocean spectrum was baked for onto the
/// resolved wind (round 39, I7): the water reads its tiles in the turned frame so the swell
/// runs the wind's way. `(1, 0)` when either direction is degenerate.
pub fn spectrum_turn(baked: [f32; 2], wind: [f32; 2]) -> [f32; 2] {
    let c = baked[0] * wind[0] + baked[1] * wind[1];
    let s = baked[0] * wind[1] - baked[1] * wind[0];
    let norm = c.hypot(s);
    if norm > 1e-4 && norm.is_finite() {
        [c / norm, s / norm]
    } else {
        [1.0, 0.0]
    }
}

/// The wind the sea is raised by: the map's one wind (RENDER-01-27), so the swell, the clouds'
/// drift and the foliage's sway agree.
pub use crate::environment::Wind;

/// One Gerstner wave: its wave vector (radians per world unit, `(x, z)`), amplitude and phase.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wave {
    pub k: [f32; 2],
    pub amplitude: f32,
    pub phase: f32,
}

impl Wave {
    /// The angular frequency of deep-water gravity waves: `sqrt(g |k|)`.
    pub fn omega(self) -> f32 {
        (GRAVITY * (self.k[0].hypot(self.k[1]))).sqrt()
    }

    /// The surface height this wave alone lifts at `(x, z)` after `t` seconds (no horizontal
    /// displacement: the height field at the undisplaced point).
    pub fn height(self, x: f32, z: f32, t: f32) -> f32 {
        self.amplitude * (self.k[0] * x + self.k[1] * z - self.omega() * t + self.phase).cos()
    }
}

/// The deterministic generator the spectrum draws from (SplitMix64).
#[derive(Clone, Debug)]
struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0..1`.
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// The Phillips spectrum's energy density at wave vector `k` for `wind` (directional spread
/// `cos^4` towards the wind, so the swell runs in long crests; the waves against it nearly
/// gone, the shortest damped).
pub fn phillips(k: [f32; 2], wind: Wind) -> f32 {
    let kl = k[0].hypot(k[1]);
    if kl <= 1e-6 {
        return 0.0;
    }
    let big_l = wind.speed * wind.speed / GRAVITY;
    let cos = (k[0] * wind.direction[0] + k[1] * wind.direction[1]) / kl;
    let spread = if cos < 0.0 {
        0.03 * cos.powi(4)
    } else {
        cos.powi(4)
    };
    let small = 0.002 * big_l;
    (-1.0 / (kl * big_l).powi(2)).exp() / kl.powi(4) * spread * (-(kl * small).powi(2)).exp()
}

/// The ocean's two tiles: for each, [`WAVES_PER_CASCADE`] waves on the tile's periodic lattice
/// (wave vectors `2 pi / size x (m, n)`), drawn in log-spaced wavelength bins in proportion to
/// the spectrum, each bin's energy shared by its waves; scaled so the whole sea's significant
/// wave height is [`SEA_WAVE_HEIGHT`]. Deterministic in `seed`.
pub fn ocean_spectrum(wind: Wind, seed: u64) -> [Vec<Wave>; 2] {
    const BINS: usize = 16;
    const PER_BIN: usize = WAVES_PER_CASCADE / BINS;
    let mut rng = SplitMix(seed);
    let mut cascades: [Vec<Wave>; 2] = [Vec::new(), Vec::new()];
    let mut variance = 0.0f64;
    for (c, waves) in cascades.iter_mut().enumerate() {
        let (Some(&size), Some(&[short, long])) = (CASCADE_TILES.get(c), CASCADE_BANDS.get(c))
        else {
            continue;
        };
        let dk = std::f32::consts::TAU / size;
        let k_lo = std::f32::consts::TAU / long;
        let k_hi = std::f32::consts::TAU / short;
        let reach = (k_hi / dk).ceil() as i32;
        // Every lattice point in the band, by bin, with its energy.
        let mut bins: Vec<Vec<([f32; 2], f32)>> = vec![Vec::new(); BINS];
        for m in -reach..=reach {
            for n in -reach..=reach {
                let k = [m as f32 * dk, n as f32 * dk];
                let kl = k[0].hypot(k[1]);
                if kl < k_lo || kl >= k_hi || kl <= 0.0 {
                    continue;
                }
                let bin = ((kl / k_lo).ln() / (k_hi / k_lo).ln() * BINS as f32) as usize;
                let energy = phillips(k, wind) * dk * dk;
                if let Some(b) = bins.get_mut(bin.min(BINS - 1)) {
                    b.push((k, energy));
                }
            }
        }
        for bin in &bins {
            let total: f32 = bin.iter().map(|e| e.1).sum();
            if total <= 0.0 || bin.is_empty() {
                continue;
            }
            // Draw PER_BIN distinct points in proportion to their energy.
            let mut taken: Vec<usize> = Vec::with_capacity(PER_BIN);
            for _ in 0..PER_BIN.min(bin.len()) {
                let free: f32 = bin
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !taken.contains(i))
                    .map(|(_, e)| e.1)
                    .sum();
                let mut pick = rng.unit() * free;
                let mut chosen = None;
                for (i, e) in bin.iter().enumerate() {
                    if taken.contains(&i) {
                        continue;
                    }
                    chosen = Some(i);
                    pick -= e.1;
                    if pick <= 0.0 {
                        break;
                    }
                }
                if let Some(i) = chosen {
                    taken.push(i);
                }
            }
            // The bin's variance shared by its waves: a^2 / 2 each.
            let amplitude = (2.0 * total / taken.len().max(1) as f32).sqrt();
            for &i in &taken {
                if let Some(&(k, _)) = bin.get(i) {
                    waves.push(Wave {
                        k,
                        amplitude,
                        phase: rng.unit() * std::f32::consts::TAU,
                    });
                    variance += f64::from(amplitude * amplitude) * 0.5;
                }
            }
        }
    }
    // Significant wave height = 4 sqrt(variance).
    let scale = if variance > 0.0 {
        SEA_WAVE_HEIGHT / (4.0 * variance.sqrt() as f32)
    } else {
        0.0
    };
    for waves in &mut cascades {
        for w in waves.iter_mut() {
            w.amplitude *= scale;
        }
        // The shader reads exactly WAVES_PER_CASCADE per tile; pad with silent waves.
        while waves.len() < WAVES_PER_CASCADE {
            waves.push(Wave {
                k: [1.0, 0.0],
                amplitude: 0.0,
                phase: 0.0,
            });
        }
        waves.truncate(WAVES_PER_CASCADE);
    }
    cascades
}

/// The sea's camera-following grid: `side + 1` vertices a side around its centre, uniform at
/// `spacing` up to ring `core`, then each ring further by a factor that reaches `reach` at the
/// outermost ring (`R(rho) = spacing (core + tau (e^((rho - core) / tau) - 1))`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeaGrid {
    pub side: u32,
    pub spacing: f32,
    pub core: u32,
    pub reach: f32,
}

/// The sea grid the renderer draws (ours: 384 quads a side, 0.3 units in a 21.6-unit core,
/// reaching 4000 units).
pub const SEA_GRID: SeaGrid = SeaGrid {
    side: 384,
    spacing: 0.3,
    core: 72,
    reach: 4000.0,
};

impl SeaGrid {
    fn half(self) -> u32 {
        self.side / 2
    }

    /// The growth constant `tau` that makes the outermost ring reach [`SeaGrid::reach`].
    pub fn tau(self) -> f32 {
        let rings = self.half().saturating_sub(self.core) as f32;
        let wanted = self.reach / self.spacing - self.core as f32;
        if rings <= 0.0 || wanted <= rings {
            return 1e6;
        }
        // tau (e^(rings / tau) - 1) falls as tau grows: bisect.
        let (mut lo, mut hi) = (0.5f32, 1e5f32);
        for _ in 0..80 {
            let mid = 0.5 * (lo + hi);
            let r = mid * ((rings / mid).min(80.0).exp() - 1.0);
            if r > wanted {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        0.5 * (lo + hi)
    }

    /// The world distance of ring `rho` from the centre.
    pub fn radius(self, rho: f32) -> f32 {
        let core = self.core as f32;
        if rho <= core {
            return self.spacing * rho;
        }
        let tau = self.tau();
        self.spacing * (core + tau * (((rho - core) / tau).min(80.0).exp() - 1.0))
    }

    /// The grid's mesh: each vertex carries its integer grid position `(i, 0, j)`, the vertex
    /// shader places it around the centre.
    pub fn mesh(self) -> (Vec<Vertex>, Vec<u32>) {
        let half = self.half() as i32;
        let n = self.side + 1;
        let mut vertices = Vec::with_capacity((n * n) as usize);
        for j in -half..=half {
            for i in -half..=half {
                vertices.push(Vertex {
                    position: [i as f32, 0.0, j as f32],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                });
            }
        }
        let mut indices = Vec::with_capacity((self.side * self.side * 6) as usize);
        for j in 0..self.side {
            for i in 0..self.side {
                let a = j * n + i;
                let b = a + 1;
                let c = a + n;
                let d = c + 1;
                // Split along the diagonal pointing at the centre, so the rings stay symmetric.
                let towards = (i < self.half()) == (j < self.half());
                if towards {
                    indices.extend_from_slice(&[a, c, d, a, d, b]);
                } else {
                    indices.extend_from_slice(&[a, c, b, b, c, d]);
                }
            }
        }
        (vertices, indices)
    }
}

/// The level, ground and shore distance of the map's water, per cell (`y * side + x`).
#[derive(Clone, Debug, PartialEq)]
pub struct WaterField {
    pub side: usize,
    /// The terrain's height at each grid vertex as drawn, world units (the void, raw 0, at
    /// [`crate::terrain::VOID_DRAWN_DEPTH`](crate::terrain::VOID_DRAWN_DEPTH), the depth the mesh
    /// draws it at, so the water's floor and the drawn floor agree at the coast).
    pub ground: Vec<f32>,
    /// Whether a grid vertex is the void: under the sea it counts as deep water past the
    /// first half cell (`deep_ground`).
    pub void: Vec<bool>,
    /// Whether a lake's own surface covers a grid point (ours, round 36). The sea's grid reads
    /// it so its plane never draws over a lake's cells (finding 5: the pond north of the
    /// monument read as the sea's plane, so a lake's quality reach did not show there); it is
    /// carried in the level texture's `w`.
    pub lake: Vec<bool>,
    /// The water level over each cell: a lake's level where a lake covers it, else the sea's.
    pub level: Vec<f32>,
    /// The distance from each cell's centre to the nearest dry cell, world units, capped at
    /// [`SHORE_REACH`].
    pub shore: Vec<f32>,
    /// Every cell the water covers (its centre, at its level), for choosing the plane a planar
    /// reflection mirrors (ours, RENDER-01-23).
    water: Vec<[f32; 3]>,
    /// The water's reach in boxes (x, y, z low, then high): the covered cells in tiles of
    /// 16 cells, and four slabs of the open sea around the map. What the mirror pass's scissor
    /// bounds (PERF-01-GPU-61).
    boxes: Vec<[f32; 6]>,
    /// The distinct water levels a frame can pick its mirror plane from: the sea first, then each
    /// lake's level (ours, RENDER-01-26).
    planes: Vec<f32>,
}

/// The sea's look. **Calm** is the shipped water (RENDER-01-23); the three wild looks are the
/// lore study of RENDER-01-26, chosen only by a scenario step (`sea swell|magic|flash`), never by
/// default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeaLook {
    /// The shipped sea (RENDER-01-23).
    #[default]
    Calm,
    /// The wild study's grey storm swell.
    Swell,
    /// The wild study's magic-lit storm (cold light in the crests and the troughs).
    Magic,
    /// The wild study's lightning moment (`flash` says how bright the strike is).
    Flash,
}

impl SeaLook {
    /// The look a scenario word names, case-insensitive.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "calm" => Self::Calm,
            "swell" | "wild" => Self::Swell,
            "magic" => Self::Magic,
            "flash" | "lightning" => Self::Flash,
            _ => return None,
        })
    }

    /// The number the shader's `sea.x` carries: 0 calm, then the wild modes.
    pub fn code(self) -> f32 {
        match self {
            Self::Calm => 0.0,
            Self::Swell => 1.0,
            Self::Magic => 2.0,
            Self::Flash => 3.0,
        }
    }

    /// Whether the look is one of the wild study's.
    pub fn is_wild(self) -> bool {
        self != Self::Calm
    }
}

/// The ground the void (raw height 0) stands for past the coast: very deep.
pub const VOID_GROUND: f32 = -1000.0;

/// How far the moving sea's mean stands above raw height 0, world units (ours). The engine's
/// own level is `Ocean:SetLevel(3)` (RENDER-01-13, raw 3 = 0.03 units at +0xC of the ocean's
/// set-up 0x00892CB0); ours added [`SEA_LIFT`] because the coast's last cells stand at raw 100
/// and more on Greyfell, so the waterline should sit onto its slope (0.55 until the owner asked
/// for the seam cover, water2): **the sea now rides 2 m high to cover the island's seams**
/// (owner-directed, RENDER-01-13 at this lane): the plane stands at 2.58, the drawn void floor
/// (`terrain::VOID_DRAWN_DEPTH` −4) stays 6.6 under it, and the sea floods the coast's low
/// cells up to raw 258.
pub const SEA_LIFT: f32 = 2.55;

/// The near water's takeover, metres of camera height **over the water surface** (ours, water2:
/// the owner's "the ocean stays the distant version until way closer proximity — this looks
/// stylistically better"). Below [`NEAR_WATER_NEAR`] the sea shows the full look (the planar
/// mirror, the wakes' and splashes' ripples); at [`NEAR_WATER_FAR`] and beyond it holds the
/// shipped distant look (the engine's own two normal layers over the body colour and the coast's
/// breaking train, which read at any distance); the band in between is three times the near
/// range, so a zoom crosses it without a step. Lakes are near-scale bodies: they keep the mirror
/// at every distance (`near_gain` in `fs_water`).
///
/// 10 and 30 because the standard RTS camera reads the sea from about 25 to 70 metres up (the
/// combat zoom to the surveillance one) — at those heights the flat two-layer look is the
/// engine's own and the mirror buys nothing the sky cube does not already give, while the
/// mirror's detail only shows when the surface is within reach of the camera (the third-person
/// view at 2..8 metres and the low waterside pans).
pub const NEAR_WATER_NEAR: f32 = 10.0;
pub const NEAR_WATER_FAR: f32 = 30.0;

/// The reflection handover band (RENDER-01-33): the camera's view pitch (radians, positive
/// down) across which the planar mirror hands the reflection to the sky cube. A low RPG
/// camera (inside the start) keeps the approved mirror; tilted past the end the mirror's
/// weight is zero everywhere, so the mirror pass can be skipped.
pub const REFLECTION_HANDOVER_START: f32 = 0.44;
pub const REFLECTION_HANDOVER_END: f32 = 0.79;

/// The horizon's flattening band, world units from the eye (round 48, the r45 open
/// "single-pixel sparkles"): the sea's far displacement dies to a flat plane across it, so the
/// sea-sky boundary is one clean line instead of the two-row sawtooth of specks the displaced
/// far field drew. The far shading keeps its swell (the slope weight is separate); the near
/// sea is untouched.
pub const SEA_STILL_NEAR: f32 = 900.0;
pub const SEA_STILL_FAR: f32 = 1800.0;

/// How far the sea grid's outermost ring is carried, world units from the grid's centre (ours,
/// vis-ocean-r48, RENDER-01-36): the grid's own rings end at [`SeaGrid::reach`], and from a high
/// camera the sea stopped there, well under the horizon, with the sky's below-horizon fill
/// showing between (a hard line across the frame). The last ring is a skirt to this radius, so
/// the flat far sea meets the sky at the horizon itself (from 200 units up the gap left is a
/// twentieth of a degree, under a pixel). Its depth is held inside the far plane by the vertex
/// stage.
pub const SEA_HORIZON: f32 = 400_000.0;

/// The sea's far edge dissolves across this band (world units from the eye; round 48): the
/// edge's sub-pixel steps aliased into the horizon's single-pixel specks. Since the skirt
/// ([`SEA_HORIZON`]) the edge is the horizon itself, where the sea is wholly the fog colour and
/// the sky below the horizon the same fog colour, so the fade reads as nothing. The band ends
/// under the skirt's radius on every direction (its axes are the nearest).
pub const SEA_EDGE_FADE_START: f32 = 300_000.0;
pub const SEA_EDGE_FADE_END: f32 = 390_000.0;

/// The distant sea's band (ours, vis-ocean-r48, RENDER-01-36), world units from the eye: inside
/// [`FAR_SEA_START`] the sea is drawn exactly as before (the approved near and medium look);
/// across the band the statistical far shading (a wind-driven slope variance in place of the
/// wave tiles, a mean-Fresnel sky reflection, a microfacet sun glint, haze towards the sky's
/// own horizon) takes over, wholly from [`FAR_SEA_FULL`].
pub const FAR_SEA_START: f32 = 350.0;
pub const FAR_SEA_FULL: f32 = 800.0;

/// How far under the ground a sight line must run to count as hidden ([WaterField::box_hidden_from]).
const HIDDEN_CLEARANCE: f32 = 3.0;

/// The sea's mean level, world units.
pub fn sea_level() -> f32 {
    f32::from(crate::water::SEA_LEVEL) * HEIGHT_UNIT + SEA_LIFT
}

/// Whether `level` is the sea's own plane (within a unit of it; a lake's own level is always
/// farther up on Greyfell and in the synthetic scenes, ours): the sea's side of the mirror
/// pass's near gate (water2).
pub fn is_sea_plane(level: f32) -> bool {
    (level - sea_level()).abs() < 1.0
}

/// The wind ripple train's two phases at `seconds`, each wrapped at its own full turn (ours;
/// the owner's round-33 clock finding). The shader adds them to the waves' spatial phases, so
/// wrapping a phase at TAU is a whole turn of its own wave - the pattern is continuous across
/// every wrap. The old build wrapped one shared phase and multiplied the wrap by
/// [`WIND_TRAIN_SPEED_RATIO`], the second wave's irrational speed, so its crest jumped by
/// 0.618 of a turn - the surface visibly reset every 10 s. f64 keeps a long session's phase
/// exact up to its wrap.
pub fn swell_phases(seconds: f32) -> [f32; 2] {
    let tau = std::f32::consts::TAU as f64;
    let beat = seconds as f64 * f64::from(crate::water::LAKE_WAVES[2]) * tau;
    [
        (beat % tau) as f32,
        (beat * WIND_TRAIN_SPEED_RATIO % tau) as f32,
    ]
}

/// The ground under the water from the drawn ground `g` and the void's share `v` of a point
/// (both bilinear): the drawn ground over the first half cell into the void, then very deep.
pub fn deep_ground(g: f32, v: f32) -> f32 {
    let t = ((v - 0.5) / 0.5).clamp(0.0, 1.0);
    g + VOID_GROUND * t * t * (3.0 - 2.0 * t)
}

impl WaterField {
    /// The field of a height field (`side x side` raw heights) with the lakes' levels by cell.
    pub fn new(
        side: usize,
        heights: &[u16],
        lake_levels: &[(usize, usize, f32)],
        sea: f32,
    ) -> Self {
        let ground: Vec<f32> = heights
            .iter()
            .map(|&h| {
                if h == 0 {
                    -crate::terrain::VOID_DRAWN_DEPTH
                } else {
                    f32::from(h) * HEIGHT_UNIT
                }
            })
            .collect();
        let void: Vec<bool> = heights.iter().map(|&h| h == 0).collect();
        let mut level = vec![sea; side * side];
        let mut lake = vec![false; side * side];
        for &(x, y, l) in lake_levels {
            if x < side && y < side {
                if let Some(slot) = level.get_mut(y * side + x) {
                    *slot = l;
                }
                if let Some(slot) = lake.get_mut(y * side + x) {
                    *slot = true;
                }
            }
        }
        let mut field = WaterField {
            side,
            ground,
            void,
            lake,
            level,
            shore: Vec::new(),
            water: Vec::new(),
            boxes: Vec::new(),
            planes: Vec::new(),
        };
        field.shore = field.shore_distance();
        field.planes.push(sea);
        // The covered cells, for the reflection plane: their centres at their levels.
        for y in 0..side {
            for x in 0..side {
                if field.dry(x, y) {
                    continue;
                }
                let l = field.level.get(y * side + x).copied().unwrap_or(sea);
                field.water.push([
                    (x as f32 + 0.5) * CELL_SIZE,
                    l,
                    (y as f32 + 0.5) * CELL_SIZE,
                ]);
                if (l - sea).abs() > 0.05
                    && field.planes.iter().all(|&p| (p - l).abs() > 0.05)
                    && field.planes.len() < 8
                {
                    field.planes.push(l);
                }
            }
        }
        field.boxes = field.build_boxes(sea);
        field
    }

    /// The water's boxes ([`WaterField::boxes`]): 16-cell tiles of the covered cells and the
    /// open sea's four slabs round the map (the sea grid runs far past the map's edge).
    fn build_boxes(&self, sea: f32) -> Vec<[f32; 6]> {
        let tile = 16.0 * CELL_SIZE;
        let half = 0.5 * CELL_SIZE;
        let mut tiles: std::collections::BTreeMap<(i32, i32), [f32; 6]> =
            std::collections::BTreeMap::new();
        for c in &self.water {
            let key = ((c[0] / tile) as i32, (c[2] / tile) as i32);
            let b = tiles.entry(key).or_insert([
                c[0] - half,
                c[1],
                c[2] - half,
                c[0] + half,
                c[1],
                c[2] + half,
            ]);
            b[0] = b[0].min(c[0] - half);
            b[1] = b[1].min(c[1]);
            b[2] = b[2].min(c[2] - half);
            b[3] = b[3].max(c[0] + half);
            b[4] = b[4].max(c[1]);
            b[5] = b[5].max(c[2] + half);
        }
        let mut boxes: Vec<[f32; 6]> = tiles.into_values().collect();
        let side = self.side as f32 * CELL_SIZE;
        // Square tiles of the open sea round the map (small, so one that straddles the camera
        // plane is a near one and the screen rectangle stays tight).
        let (open, ring) = (256.0_f32, 10_i32);
        let across = (side / open).ceil() as i32;
        for gx in -ring..across + ring {
            for gz in -ring..across + ring {
                let (x, z) = (gx as f32 * open, gz as f32 * open);
                if x >= 0.0 && z >= 0.0 && x + open <= side && z + open <= side {
                    continue;
                }
                boxes.push([x, sea, z, x + open, sea, z + open]);
            }
        }
        boxes
    }

    /// The water's reach in boxes, for bounding where the water can be on screen.
    pub fn boxes(&self) -> &[[f32; 6]] {
        &self.boxes
    }

    /// Whether the terrain hides all of a box's water from `eye` (PERF-01-GPU-61): every point of
    /// a 5 x 5 grid over the box's footprint, at its top plus the swell, has a line of sight to
    /// the eye that runs under the ground by at least [`HIDDEN_CLEARANCE`] somewhere. The ground
    /// height tested is the lowest of the four grid vertices around a sample, below the surface
    /// the bilinear ground would give, and the march steps half a cell, so a thin ridge can
    /// only make the test say "visible", never "hidden".
    pub fn box_hidden_from(&self, eye: Vec3, b: &[f32; 6]) -> bool {
        let top = b[4] + 3.0;
        for iz in 0..5 {
            for ix in 0..5 {
                let p = Vec3::new(
                    b[0] + (b[3] - b[0]) * ix as f32 / 4.0,
                    top,
                    b[2] + (b[5] - b[2]) * iz as f32 / 4.0,
                );
                if !self.ray_under_ground(eye, p) {
                    return false;
                }
            }
        }
        true
    }

    /// Whether the line from `eye` to `p` dips under the ground by [`HIDDEN_CLEARANCE`].
    fn ray_under_ground(&self, eye: Vec3, p: Vec3) -> bool {
        let d = p - eye;
        let steps = ((d.length() / (0.5 * CELL_SIZE)).ceil() as usize).clamp(2, 4000);
        for s in 1..steps {
            let t = s as f32 / steps as f32;
            let (x, y, z) = (eye.x + d.x * t, eye.y + d.y * t, eye.z + d.z * t);
            let (gx, gz) = (x / CELL_SIZE, z / CELL_SIZE);
            if gx < 0.0 || gz < 0.0 {
                continue;
            }
            let (x0, z0) = (gx.floor() as usize, gz.floor() as usize);
            if x0 + 1 >= self.side || z0 + 1 >= self.side {
                continue;
            }
            let at = |dx: usize, dz: usize| {
                self.ground
                    .get((z0 + dz) * self.side + x0 + dx)
                    .copied()
                    .unwrap_or(f32::NEG_INFINITY)
            };
            let low = at(0, 0).min(at(1, 0)).min(at(0, 1)).min(at(1, 1));
            if low > y + HIDDEN_CLEARANCE {
                return true;
            }
        }
        false
    }

    /// The field of a scene: its terrain's heights and its lakes' levels (read back from the
    /// water mesh's lake submesh: each lake triangle's cell takes its height). `None` without a
    /// terrain.
    pub fn from_scene(scene: &Scene, sea: f32) -> Option<WaterField> {
        let surface = scene.terrain_surface.as_ref()?;
        let side = surface.side;
        if side < 2 || surface.heights.len() != side * side {
            return None;
        }
        let levels = water_cells(scene);
        Some(WaterField::new(side, &surface.heights, &levels, sea))
    }

    fn ground_at(&self, x: usize, y: usize) -> f32 {
        self.ground.get(y * self.side + x).copied().unwrap_or(0.0)
    }

    fn void_at(&self, x: usize, y: usize) -> f32 {
        f32::from(u8::from(
            self.void.get(y * self.side + x).copied().unwrap_or(true),
        ))
    }

    /// Whether a cell is dry: its mean ground stands at or above its water level.
    pub fn dry(&self, x: usize, y: usize) -> bool {
        if x + 1 >= self.side || y + 1 >= self.side {
            return false;
        }
        let corners = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)];
        let v: f32 = corners
            .iter()
            .map(|&(a, b)| self.void_at(a, b))
            .sum::<f32>()
            * 0.25;
        let g: f32 = corners
            .iter()
            .map(|&(a, b)| self.ground_at(a, b))
            .sum::<f32>()
            * 0.25;
        let g = deep_ground(g, v);
        let level = self.level.get(y * self.side + x).copied().unwrap_or(0.0);
        g >= level
    }

    /// The chamfer distance (1, sqrt 2 cells) from every cell to the nearest dry one.
    fn shore_distance(&self) -> Vec<f32> {
        let n = self.side;
        let mut d = vec![SHORE_REACH; n * n];
        for y in 0..n {
            for x in 0..n {
                if self.dry(x, y) {
                    if let Some(v) = d.get_mut(y * n + x) {
                        *v = 0.0;
                    }
                }
            }
        }
        let diag = CELL_SIZE * std::f32::consts::SQRT_2;
        let relax = |d: &mut Vec<f32>, x: usize, y: usize, nx: isize, ny: isize, step: f32| {
            if nx < 0 || ny < 0 || nx as usize >= n || ny as usize >= n {
                return;
            }
            let o = d
                .get(ny as usize * n + nx as usize)
                .copied()
                .unwrap_or(SHORE_REACH)
                + step;
            if let Some(v) = d.get_mut(y * n + x) {
                if o < *v {
                    *v = o;
                }
            }
        };
        for y in 0..n {
            for x in 0..n {
                let (xi, yi) = (x as isize, y as isize);
                relax(&mut d, x, y, xi - 1, yi, CELL_SIZE);
                relax(&mut d, x, y, xi, yi - 1, CELL_SIZE);
                relax(&mut d, x, y, xi - 1, yi - 1, diag);
                relax(&mut d, x, y, xi + 1, yi - 1, diag);
            }
        }
        for y in (0..n).rev() {
            for x in (0..n).rev() {
                let (xi, yi) = (x as isize, y as isize);
                relax(&mut d, x, y, xi + 1, yi, CELL_SIZE);
                relax(&mut d, x, y, xi, yi + 1, CELL_SIZE);
                relax(&mut d, x, y, xi + 1, yi + 1, diag);
                relax(&mut d, x, y, xi - 1, yi + 1, diag);
            }
        }
        d
    }

    /// The shore texels: per cell `(distance, d/dx, d/dz, 0)` (the gradient points away from
    /// the shore), as half floats.
    pub fn shore_texels(&self) -> Vec<u16> {
        let n = self.side;
        let at = |x: isize, y: isize| {
            let x = x.clamp(0, n as isize - 1) as usize;
            let y = y.clamp(0, n as isize - 1) as usize;
            self.shore.get(y * n + x).copied().unwrap_or(SHORE_REACH)
        };
        let mut out = Vec::with_capacity(n * n * 4);
        for y in 0..n as isize {
            for x in 0..n as isize {
                let gx = (at(x + 1, y) - at(x - 1, y)) / (2.0 * CELL_SIZE);
                let gz = (at(x, y + 1) - at(x, y - 1)) / (2.0 * CELL_SIZE);
                for v in [at(x, y), gx, gz, 0.0] {
                    out.push(f16_bits(v));
                }
            }
        }
        out
    }

    /// The ground and level texels: per grid point `(drawn ground, level, void, lake)`. The
    /// `w` carries whether a lake's own surface covers the point (round 36), so the sea's grid
    /// can leave a lake's cells to the lake's own mesh.
    pub fn level_texels(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.side * self.side * 4);
        for (i, g) in self.ground.iter().enumerate() {
            let void = f32::from(u8::from(self.void.get(i).copied().unwrap_or(false)));
            let lake = f32::from(u8::from(self.lake.get(i).copied().unwrap_or(false)));
            out.extend_from_slice(&[*g, self.level.get(i).copied().unwrap_or(0.0), void, lake]);
        }
        out
    }

    /// The water's depth at a point (world `x`, `z`): the cell's level over the bilinear
    /// ground ([`deep_ground`]); negative on dry ground, very deep over the void.
    pub fn depth_at(&self, x: f32, z: f32) -> f32 {
        let (gx, gz) = (x / CELL_SIZE, z / CELL_SIZE);
        if !(gx >= 0.0 && gz >= 0.0) || gx >= (self.side - 1) as f32 || gz >= (self.side - 1) as f32
        {
            return -VOID_GROUND;
        }
        let (cx, cz) = (gx.floor() as usize, gz.floor() as usize);
        let (fx, fz) = (gx - cx as f32, gz - cz as f32);
        let bilinear = |at: &dyn Fn(usize, usize) -> f32| {
            let top = at(cx, cz) * (1.0 - fx) + at(cx + 1, cz) * fx;
            let bottom = at(cx, cz + 1) * (1.0 - fx) + at(cx + 1, cz + 1) * fx;
            top * (1.0 - fz) + bottom * fz
        };
        let ground = deep_ground(
            bilinear(&|a, b| self.ground_at(a, b)),
            bilinear(&|a, b| self.void_at(a, b)),
        );
        self.level.get(cz * self.side + cx).copied().unwrap_or(0.0) - ground
    }

    /// The water level over a point, when water stands there (ours, RENDER-01-23).
    pub fn water_level_at(&self, x: f32, z: f32) -> Option<f32> {
        if self.depth_at(x, z) <= 0.05 {
            return None;
        }
        let (cx, cz) = ((x / CELL_SIZE).floor(), (z / CELL_SIZE).floor());
        if cx < 0.0 || cz < 0.0 || cx >= (self.side - 1) as f32 || cz >= (self.side - 1) as f32 {
            return None;
        }
        self.level
            .get(cz as usize * self.side + cx as usize)
            .copied()
    }

    /// The plane a planar reflection mirrors: the water under `target`, else the water nearest
    /// the focus (ours: one reflection pass covers the dominant body; a pixel of another level
    /// falls back to the sky cube, RENDER-01-23).
    pub fn reflection_plane(&self, target: Vec3) -> f32 {
        if let Some(level) = self.water_level_at(target.x, target.z) {
            return level;
        }
        let mut best = f32::INFINITY;
        let mut level = 0.0;
        for &[x, h, z] in &self.water {
            let d = (x - target.x).powi(2) + (h - target.y).powi(2) + (z - target.z).powi(2);
            if d < best {
                best = d;
                level = h;
            }
        }
        level
    }

    /// The mirror plane's candidates and what the view holds of each (ours, RENDER-01-26): per
    /// candidate plane (in [`WaterField::planes`]'s order), how many of the view's ray grid land
    /// on that plane's own water. The choice between them, with hysteresis, is [`plane_in_view`].
    ///
    /// `forward`, `right` and `up` are the camera's basis; the two tangents are the half view
    /// angles.
    #[allow(clippy::too_many_arguments)]
    pub fn reflection_plane_hits(
        &self,
        eye: Vec3,
        forward: Vec3,
        right: Vec3,
        up: Vec3,
        tan_half_h: f32,
        tan_half_v: f32,
    ) -> Vec<(f32, u32)> {
        if self.planes.is_empty() || !tan_half_h.is_finite() || !tan_half_v.is_finite() {
            return Vec::new();
        }
        // Seven columns by five rows, over the lower part of the frame (the water is below the
        // horizon). The first row is just under the camera's level, where distant water still
        // shows (a row's rays reach it), the last sweeps down to the frame's bottom: the rows'
        // offsets are negative and grow, because water is *below* the horizon row, not above the
        // camera's centre (the pre-water2 span swung them into the sky instead, so on a shallow
        // view no near water was scored and the far sea won the view).
        const COLS: i32 = 7;
        const ROWS: i32 = 5;
        self.planes
            .iter()
            .map(|&level| {
                let mut hits = 0u32;
                for iy in 0..ROWS {
                    let y = -0.05 - 0.9 * (iy as f32 / (ROWS - 1) as f32);
                    for ix in 0..COLS {
                        let x = -0.85 + 1.7 * (ix as f32 / (COLS - 1) as f32);
                        let dir = forward + right.scale(x * tan_half_h) + up.scale(y * tan_half_v);
                        if dir.y >= -0.02 {
                            continue;
                        }
                        let t = (level - eye.y) / dir.y;
                        if !(0.0..=6000.0).contains(&t) {
                            continue;
                        }
                        let p = eye + dir.scale(t);
                        if self
                            .water_level_at(p.x, p.z)
                            .is_some_and(|l| (l - level).abs() < 0.05)
                        {
                            hits += 1;
                        }
                    }
                }
                (level, hits)
            })
            .collect()
    }

    /// Whether `level` is the sea's own plane (within a unit of [`sea_level`], ours: the sea's
    /// candidate for the mirror's near gate; a lake's level is its own and always farther up).
    pub fn is_sea_plane(&self, level: f32) -> bool {
        is_sea_plane(level)
    }

    /// The plane to mirror this frame, chosen by what the view sees (ours, RENDER-01-26): the
    /// level whose water covers most of the view's ray grid (see [`Self::reflection_plane_hits`]).
    /// The focus alone could pick a lake the frame barely showed (so the visible sea had to fall
    /// back to the sky); this picks the body the player is looking at.
    #[allow(clippy::too_many_arguments)]
    pub fn reflection_plane_in_view(
        &self,
        eye: Vec3,
        target: Vec3,
        forward: Vec3,
        right: Vec3,
        up: Vec3,
        tan_half_h: f32,
        tan_half_v: f32,
    ) -> f32 {
        plane_without_history(
            &self.reflection_plane_hits(eye, forward, right, up, tan_half_h, tan_half_v),
            || self.reflection_plane(target),
        )
    }
}

/// The ray margin by which a new plane must beat the held one before the mirror switches
/// (ours, RENDER-01-26). The ray grid itself stands in the way: one view ray more or less as the
/// camera moves a fraction swapped the winner frame to frame at a coast where the sea and a lake
/// share the frame, and the mirror kept slamming between the two bodies' pictures. The held plane
/// stays while it still holds rays of its own and the other body's lead is small.
pub const PLANE_SWITCH_MARGIN: u32 = 3;

/// The plane the mirror holds, given what the view sees now (`hits`, per candidate, see
/// [`WaterField::reflection_plane_hits`]) and the plane it held last (`previous`), hysteresis
/// stable (ours, RENDER-01-26). `None` when nothing is held: no ray met water and there is
/// nothing to keep or switch to.
///
/// The rule: keep the `previous` plane while it still reaches water in the view, unless another
/// plane's lead over it beats [`PLANE_SWITCH_MARGIN`]; the frame with no history (the first, or
/// after the mirror was let go) takes the plain winner.
pub fn plane_with_hysteresis(hits: &[(f32, u32)], previous: Option<f32>) -> Option<f32> {
    // The most rays a candidate holds, ties keeping the first (the field's own first plane, the
    // sea).
    let best_hits = hits.iter().fold(0u32, |best, &(_, h)| h.max(best));
    let best = hits.iter().find_map(|&(l, h)| {
        if h == best_hits && h > 0 {
            Some(l)
        } else {
            None
        }
    });
    let Some(previous) = previous else {
        return best;
    };
    let held = hits
        .iter()
        .find(|&&(l, _)| (l - previous).abs() < 0.05)
        .map_or(0, |&(_, h)| h);
    if held > 0 && best_hits <= held + PLANE_SWITCH_MARGIN {
        Some(previous)
    } else {
        best
    }
}

/// The plain winner of the view's ray grid, the fallback rule when the mirror holds nothing
/// (a frame with no history, or when no ray meets water).
fn plane_without_history(hits: &[(f32, u32)], fallback: impl FnOnce() -> f32) -> f32 {
    plane_with_hysteresis(hits, None).unwrap_or_else(fallback)
}

/// How much of the planar mirror a water pixel takes, the rest being the sky reflection (ours,
/// RENDER-01-26). Three continuous weights, never a switch: the pixel's level against the
/// mirrored plane (1 within 0.10, 0 by 0.45), the distance (the half-resolution mirror and its
/// aliasing give way to the sky far out, 1 inside 700 units, 0 by 2200) and the face (a steep
/// crest shows less of a mirror and more of the sky, 1 at `n.y` 0.85, 0 by 0.35). The sea's
/// owner-round complaint was that the reflection appeared and disappeared with the camera; a
/// product of smoothsteps cannot step.
pub fn mirror_weight(level: f32, plane: f32, distance: f32, normal_y: f32) -> f32 {
    let level_w = 1.0 - smoothstep(0.10, 0.45, (level - plane).abs());
    let far_w = 1.0 - smoothstep(700.0, 2200.0, distance);
    let face_w = smoothstep(0.35, 0.85, normal_y);
    (level_w * far_w * face_w).clamp(0.0, 1.0)
}

/// How far under the ground the drawn surface stays where the ground reaches the water's level,
/// world units (ours, RENDER-01-28). The engine's water is a flat plane at the body's level
/// (RENDER-01-13), so its edge is exactly where the ground crosses the level and no water stands
/// over the bank. A crest above that line is water drawn over dry ground in the pattern of the
/// grid's own triangles, with the lapping foam and the shallow caustics in it - the white ring the
/// owner's `Screenshots/Sea_seams.png` shows. Mirrors `SHORE_CLEARANCE` in `fluid::wgsl`.
pub const SHORE_CLEARANCE: f32 = 0.05;

/// The highest the drawn surface may stand over a ground `depth` below the level (ours,
/// RENDER-01-28): everything a crest, a ripple or the swell would add above `depth -
/// SHORE_CLEARANCE` is cut, so the surface is always under the ground it rests on and the edge is
/// the ground's own crossing of the level. A fixed gap holds between the grid's vertices too,
/// because the shader interpolates the lift and the ground alike. Mirrors `place` in
/// `fluid::wgsl`.
pub fn shore_surface_lift(depth: f32) -> f32 {
    depth - SHORE_CLEARANCE
}

/// The cells a scene's water bodies cover, with each cell's own level (world units): a lake's
/// or a sea's surface where the scene carries it. The app reads the same rule for the veil's
/// height-aware edge (`fogveil::VeilMap::with_surface`, FOG-01-WATER).
///
/// A lake part takes its level (`Shading::Water(WaterBody::Lake)`); a **sea** body drawn at its
/// own surface (`Material::water_level`) takes its submesh's heights. SF1's sea has no water
/// body in the scene (its grid is drawn from the fluid field, not a submesh), so nothing here
/// answers for it.
pub fn water_cells(scene: &Scene) -> Vec<(usize, usize, f32)> {
    let mut levels: Vec<(usize, usize, f32)> = Vec::new();
    for mesh in &scene.meshes {
        for sm in &mesh.submeshes {
            let own = scene.materials.get(sm.material).is_some_and(|m| {
                m.shading == Shading::Water(WaterBody::Lake) || m.water_level.is_some()
            });
            if own {
                lake_cells(mesh, sm.first_index, sm.index_count, &mut levels);
            }
        }
    }
    levels
}

/// The cells a lake submesh covers and their level: each triangle's centroid cell takes the
/// triangle's height.
fn lake_cells(mesh: &Mesh, first: usize, count: usize, out: &mut Vec<(usize, usize, f32)>) {
    let Some(indices) = mesh.indices.get(first..first + count) else {
        return;
    };
    let mut seen = std::collections::BTreeSet::new();
    for tri in indices.as_chunks::<3>().0 {
        let mut c = [0.0f32; 3];
        for &i in tri {
            if let Some(v) = mesh.vertices.get(i as usize) {
                for (a, p) in c.iter_mut().zip(v.position) {
                    *a += p / 3.0;
                }
            }
        }
        let (x, z) = (c[0] / CELL_SIZE, c[2] / CELL_SIZE);
        if x < 0.0 || z < 0.0 {
            continue;
        }
        let cell = (x.floor() as usize, z.floor() as usize);
        if seen.insert(cell) {
            out.push((cell.0, cell.1, c[1]));
        }
    }
}

/// The IEEE half-float bits of `v` (rounded to nearest, clamped to the finite range).
pub fn f16_bits(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let a = v.abs();
    if a.is_nan() {
        return 0x7E00;
    }
    if a >= 65504.0 {
        return sign | 0x7BFF;
    }
    if a < 6.103_515_6e-5 {
        // Subnormal: units of 2^-24.
        return sign | (a * 16_777_216.0).round() as u16;
    }
    let exp = ((a.to_bits() >> 23) & 0xFF) as i32 - 127 + 15;
    let mantissa = a.to_bits() & 0x007F_FFFF;
    let mut half = ((exp as u32) << 10) | (mantissa >> 13);
    // Round to nearest (ties away; close enough for a field).
    if mantissa & 0x1000 != 0 {
        half += 1;
    }
    sign | (half.min(0x7BFF) as u16)
}

/// The ripple simulation's window: [`SIM_TEXELS`] texels a side of [`SIM_TEXEL`] units,
/// its corner at `origin` texels (world `origin x SIM_TEXEL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimWindow {
    pub origin: [i32; 2],
}

impl SimWindow {
    /// The window centred on `focus` (world `x`, `z`), snapped to whole texels.
    pub fn around(focus: [f32; 2]) -> SimWindow {
        let half = (SIM_TEXELS / 2) as i32;
        SimWindow {
            origin: [
                (focus[0] / SIM_TEXEL).floor() as i32 - half,
                (focus[1] / SIM_TEXEL).floor() as i32 - half,
            ],
        }
    }

    /// The world position of the window's corner.
    pub fn corner(self) -> [f32; 2] {
        [
            self.origin[0] as f32 * SIM_TEXEL,
            self.origin[1] as f32 * SIM_TEXEL,
        ]
    }

    /// Whether a world point lies inside, `margin` units in from the edge.
    pub fn holds(self, x: f32, z: f32, margin: f32) -> bool {
        let [cx, cz] = self.corner();
        let size = SIM_TEXELS as f32 * SIM_TEXEL;
        x >= cx + margin && z >= cz + margin && x <= cx + size - margin && z <= cz + size - margin
    }
}

/// One push on the water this frame: where, how wide, the force (units per second², negative
/// pushes down) and the foam it raises per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Disturbance {
    pub at: [f32; 2],
    pub radius: f32,
    pub force: f32,
    pub foam: f32,
}

/// An impact on the water: a spell landing, something falling in. It pushes the surface down
/// for [`SPLASH_SECONDS`] from `time`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Splash {
    pub at: [f32; 2],
    pub strength: f32,
    pub time: f32,
}

/// How long a splash pushes, seconds.
pub const SPLASH_SECONDS: f32 = 0.12;

/// The figures' and the splashes' pushes on the water, frame to frame.
#[derive(Clone, Debug, Default)]
pub struct Interaction {
    /// Each figure node's position the frame before, and that frame's time.
    previous: std::collections::BTreeMap<usize, Vec3>,
    /// Each wading figure's travel since its last footstep, world units.
    stride: std::collections::BTreeMap<usize, f32>,
    last_time: Option<f32>,
    splashes: Vec<Splash>,
}

/// A footstep's stride: half the walk cycle's travel (the human library's `walkcycle` 1.4
/// cells, RENDER-01-20; a cycle is two plants), so each foot's landing sends its own wave.
pub const WALK_STRIDE: f32 = 0.7 * crate::std_camera::CELL_SIZE;
/// The impulse a footstep gives the water (ours, by eye on the wading captures: a kick that
/// reads as a ring from the RTS camera, about a third of a strength-1 splash). It is shared
/// over the frame's simulation steps, so the impulse is the same at any frame rate.
pub const FOOTSTEP_IMPULSE: f32 = -0.9;
/// The foam a footstep raises over its frame (ours).
pub const FOOTSTEP_FOAM: f32 = 1.4;
/// The footstep's reach, world units (ours: a boot's print, a touch wider than the wake's
/// Gaussian, so the ring reads).
pub const FOOTSTEP_RADIUS: f32 = 0.5;
/// The least speed a footstep comes from (ours): slower than this is a shuffle, not a step.
pub const FOOTSTEP_MIN_SPEED: f32 = 0.15;

/// A figure's push per unit of speed (ours).
const WAKE_FORCE: f32 = -2.2;
/// A standing figure's gentle push, amplitude (ours).
const IDLE_FORCE: f32 = 0.8;
/// A splash's push per unit of strength (ours).
const SPLASH_FORCE: f32 = -22.0;

impl Interaction {
    /// Queue a splash.
    pub fn splash(&mut self, splash: Splash) {
        if self.splashes.len() < MAX_DISTURBANCES {
            self.splashes.push(splash);
        }
    }

    /// The disturbances of the frame that ends at `time`: each figure standing in water (by
    /// `field`) pushes in proportion to its speed since the last frame plus a slow bob, each
    /// wading figure that has walked a stride plants a foot (a short push and foam, its
    /// impulse shared over the frame's `steps` simulation steps so the kick is the same at any
    /// frame rate), and each splash for the share of its push this frame covers. Only what
    /// lies inside `window`.
    #[allow(clippy::too_many_arguments)]
    pub fn disturbances(
        &mut self,
        figures: &[(usize, Vec3)],
        field: Option<&WaterField>,
        window: SimWindow,
        time: f32,
        steps: u32,
    ) -> Vec<Disturbance> {
        let dt = self.last_time.map_or(0.0, |t| (time - t).clamp(0.0, 0.25));
        self.last_time = Some(time);
        // The impulse a one-frame disturbance delivers: its force acts on every simulation step
        // of the frame, so per-step force = impulse / (steps x step).
        let per_step = 1.0 / (steps.max(1) as f32 * SIM_STEP);
        let mut out = Vec::new();
        let mut seen = std::collections::BTreeMap::new();
        for &(node, p) in figures {
            let speed = match self.previous.get(&node) {
                Some(q) if dt > 0.0 => {
                    let d = Vec3::new(p.x - q.x, 0.0, p.z - q.z).length() / dt;
                    if d.is_finite() && d < 30.0 {
                        d
                    } else {
                        0.0
                    }
                }
                _ => 0.0,
            };
            seen.insert(node, p);
            let Some(field) = field else {
                continue;
            };
            let depth = field.depth_at(p.x, p.z);
            if depth <= 0.05 || depth > 50.0 || !window.holds(p.x, p.z, 2.0) {
                continue;
            }
            let wet = (depth / 0.6).min(1.0);
            let bob = (time * 2.3 + node as f32 * 0.7).sin() * IDLE_FORCE;
            out.push(Disturbance {
                at: [p.x, p.z],
                radius: 0.45,
                force: (WAKE_FORCE * speed + bob) * wet,
                foam: (speed * 0.4).min(1.0) * wet,
            });
            // The footstep: the travel since the last plant is the wading figure's own; a full
            // stride lands a foot where the figure stands now (RENDER-01-20's walk cycle).
            if speed >= FOOTSTEP_MIN_SPEED {
                let stride = self.stride.entry(node).or_default();
                *stride += speed * dt;
                if *stride >= WALK_STRIDE {
                    *stride -= WALK_STRIDE;
                    out.push(Disturbance {
                        at: [p.x, p.z],
                        radius: FOOTSTEP_RADIUS,
                        force: FOOTSTEP_IMPULSE * per_step,
                        foam: FOOTSTEP_FOAM * per_step,
                    });
                }
            }
        }
        self.stride.retain(|node, _| seen.contains_key(node));
        self.previous = seen;
        // Splashes: the overlap of each one's push with this frame.
        let start = time - dt;
        self.splashes
            .retain(|s| s.time + SPLASH_SECONDS > start - 1.0);
        for s in &self.splashes {
            let overlap = (time.min(s.time + SPLASH_SECONDS) - start.max(s.time)).max(0.0);
            if overlap <= 0.0 || dt <= 0.0 || !window.holds(s.at[0], s.at[1], 1.0) {
                continue;
            }
            let share = overlap / dt;
            out.push(Disturbance {
                at: s.at,
                radius: 0.6 + 0.5 * s.strength.sqrt(),
                force: SPLASH_FORCE * s.strength * share,
                foam: 4.0 * s.strength * share,
            });
        }
        self.splashes.retain(|s| s.time + SPLASH_SECONDS > time);
        // The nearest to the window's middle first, at most MAX_DISTURBANCES.
        let [cx, cz] = window.corner();
        let mid = SIM_TEXELS as f32 * SIM_TEXEL * 0.5;
        out.sort_by(|a, b| {
            let da = (a.at[0] - cx - mid).hypot(a.at[1] - cz - mid);
            let db = (b.at[0] - cx - mid).hypot(b.at[1] - cz - mid);
            da.total_cmp(&db)
        });
        out.truncate(MAX_DISTURBANCES);
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::scene::{Material, SubMeshRange};

    fn wind() -> Wind {
        Wind::from_cloud_layer(crate::environment::CLOUD_LAYER)
    }

    /// Round 39 I7: the swell is read in the wind's frame. The turn takes the baked direction
    /// onto the resolved one, is the identity for equal winds and survives a degenerate wind.
    #[test]
    fn the_spectrum_turns_the_baked_wind_onto_the_resolved_one() {
        let turn = |b: [f32; 2], w: [f32; 2]| {
            let [c, s] = spectrum_turn(b, w);
            [c * b[0] - s * b[1], s * b[0] + c * b[1]]
        };
        assert_eq!(spectrum_turn([0.0, 1.0], [0.0, 1.0]), [1.0, 0.0]);
        for (b, w) in [
            ([0.0, 1.0], [1.0, 0.0]),
            ([1.0, 0.0], [0.0, -1.0]),
            ([0.6, 0.8], [-0.8, 0.6]),
            ([1.0, 0.0], [-1.0, 0.0]),
        ] {
            let r = turn(b, w);
            assert!(
                (r[0] - w[0]).abs() < 1e-5 && (r[1] - w[1]).abs() < 1e-5,
                "{b:?} -> {r:?}"
            );
        }
        assert_eq!(spectrum_turn([0.0, 0.0], [1.0, 0.0]), [1.0, 0.0]);
    }

    #[test]
    fn the_wind_follows_the_cloud_layer() {
        let w = wind();
        // A quarter turn: along +z.
        assert!(w.direction[0].abs() < 1e-5 && (w.direction[1] - 1.0).abs() < 1e-5);
        assert!((w.speed - 6.0).abs() < 1e-5);
    }

    #[test]
    fn the_spectrum_is_deterministic_periodic_and_scaled() {
        let a = ocean_spectrum(wind(), 7);
        let b = ocean_spectrum(wind(), 7);
        assert_eq!(a, b);
        let mut variance = 0.0f32;
        for (c, waves) in a.iter().enumerate() {
            assert_eq!(waves.len(), WAVES_PER_CASCADE);
            let dk = std::f32::consts::TAU / CASCADE_TILES[c];
            for w in waves.iter().filter(|w| w.amplitude > 0.0) {
                // On the tile's lattice: the tile repeats.
                for k in w.k {
                    let m = k / dk;
                    assert!((m - m.round()).abs() < 1e-3, "{m}");
                }
                variance += w.amplitude * w.amplitude * 0.5;
            }
        }
        let hs = 4.0 * variance.sqrt();
        assert!((hs - SEA_WAVE_HEIGHT).abs() < 1e-3, "{hs}");
        // The waves run with the wind, not against it.
        let along: f32 = a[0].iter().map(|w| w.k[1] * w.amplitude).sum();
        assert!(along.abs() > 0.0);
        let against = a[0]
            .iter()
            .filter(|w| w.k[1] < 0.0 && w.amplitude > 0.0)
            .count();
        assert!(against < WAVES_PER_CASCADE / 3, "{against}");
    }

    #[test]
    fn a_wave_travels_at_its_phase_speed() {
        let w = Wave {
            k: [0.5, 0.0],
            amplitude: 1.0,
            phase: 0.0,
        };
        let c = w.omega() / 0.5;
        let t = 1.3;
        assert!((w.height(c * t, 0.0, t) - w.height(0.0, 0.0, 0.0)).abs() < 1e-4);
    }

    /// RENDER-01-36: the far shading takes over inside the grid's own rings (the medium sea
    /// before it is untouched), the skirt lies past the grid's reach, and the edge dissolve ends
    /// inside the skirt on every direction (its axes are the nearest).
    #[test]
    fn the_far_sea_band_sits_between_the_medium_sea_and_the_horizon_skirt() {
        const {
            assert!(FAR_SEA_START < FAR_SEA_FULL);
            assert!(FAR_SEA_FULL < SEA_GRID.reach);
            assert!(SEA_GRID.reach < SEA_EDGE_FADE_START);
            assert!(SEA_EDGE_FADE_START < SEA_EDGE_FADE_END);
            assert!(SEA_EDGE_FADE_END < SEA_HORIZON);
        }
        let src = super::wgsl::render_source();
        assert!(
            src.contains("radius = SEA_HORIZON;"),
            "the outermost ring is the skirt"
        );
        assert!(
            src.contains("out.clip.z = min(out.clip.z, out.clip.w * 0.99999);"),
            "the skirt's depth is held inside the far plane"
        );
        assert!(
            src.contains("colour = mix(colour, far_sea(in.world, v, dist, foot), far_w);"),
            "the far shading blends over the medium sea"
        );
    }

    #[test]
    fn the_sea_grid_is_uniform_in_its_core_and_reaches_the_horizon() {
        let g = SEA_GRID;
        assert!((g.radius(10.0) - 3.0).abs() < 1e-5);
        assert!((g.radius(g.core as f32) - 21.6).abs() < 1e-3);
        let outer = g.radius((g.side / 2) as f32);
        assert!((outer - g.reach).abs() / g.reach < 0.01, "{outer}");
        // Monotonic, and the spacing never shrinks.
        let mut last = 0.0;
        let mut step = 0.0;
        for rho in 1..=g.side / 2 {
            let r = g.radius(rho as f32);
            assert!(r > last);
            assert!(r - last >= step - 1e-4);
            step = r - last;
            last = r;
        }
        let (v, i) = g.mesh();
        assert_eq!(v.len(), ((g.side + 1) * (g.side + 1)) as usize);
        assert_eq!(i.len(), (g.side * g.side * 6) as usize);
        assert!(i.iter().all(|&k| (k as usize) < v.len()));
    }

    fn pond() -> WaterField {
        // 12 x 12 grid, ground 2.0 except a 4 x 4 basin of cells at 1.0 under a lake at 1.5.
        let side = 12;
        let mut heights = vec![200u16; side * side];
        for y in 4..=8 {
            for x in 4..=8 {
                heights[y * side + x] = 100;
            }
        }
        let mut levels = Vec::new();
        for y in 3..9 {
            for x in 3..9 {
                levels.push((x, y, 1.5));
            }
        }
        WaterField::new(side, &heights, &levels, 0.0)
    }

    /// The field marks a lake's own cells (round 36, finding 5): the sea's grid reads the flag so
    /// its plane never draws over a lake, whatever the lake's level is against the sea's (the
    /// pond north of the monument read as the sea's plane before).
    #[test]
    fn the_field_marks_a_lakes_cells_for_the_sea_to_avoid() {
        let f = pond();
        assert!(f.lake[5 * 12 + 5], "a lake cell is not marked");
        assert!(!f.lake[0], "dry ground off the lake is marked");
        // The flag rides in the level texture's `w` (one texel a grid point).
        let texels = f.level_texels();
        assert_eq!(texels.len(), 12 * 12 * 4);
        assert_eq!(texels[(5 * 12 + 5) * 4 + 3], 1.0);
        assert_eq!(texels[3], 0.0);
    }

    #[test]
    fn the_shore_distance_grows_from_the_dry_cells() {
        let f = pond();
        assert!(!f.dry(5, 5));
        assert!(f.dry(0, 0));
        assert!(f.dry(3, 3), "the ring's mean ground stands above the level");
        assert_eq!(f.shore[0], 0.0);
        let mid = f.shore[6 * 12 + 6];
        assert!(mid > 1.0 && mid < 4.0, "{mid}");
        // Depth: the basin floor under the lake.
        assert!((f.depth_at(6.5 * CELL_SIZE, 6.5 * CELL_SIZE) - 0.5).abs() < 1e-4);
        assert!(f.depth_at(0.5, 0.5) < 0.0);
        let texels = f.shore_texels();
        assert_eq!(texels.len(), 12 * 12 * 4);
    }

    /// The water's floor is the **drawn** void: a raw-0 cell lies at
    /// [`crate::terrain::VOID_DRAWN_DEPTH`] below 0, the depth the terrain mesh draws it at, not
    /// at raw 0. While the two disagreed, the sea over the coast's last cells was only
    /// [`SEA_LIFT`] deep, so the shallow look's caustics painted the void ring's underside white
    /// at the waterline (RENDER-01-26, the `sea_border` seam).
    #[test]
    fn the_water_floor_is_the_drawn_void() {
        let side = 8usize;
        let mut heights = vec![100u16; side * side];
        for y in 0..side {
            heights[y * side + side - 1] = 0;
        }
        let f = WaterField::new(side, &heights, &[], sea_level());
        for y in 0..side {
            let g = f.ground[y * side + side - 1];
            assert!(
                (g + crate::terrain::VOID_DRAWN_DEPTH).abs() < 1e-5,
                "the void's water floor is {g}, not the drawn -{}",
                crate::terrain::VOID_DRAWN_DEPTH
            );
        }
        // Just inside the void the sea is deeper than the 0.58 of a raw-0 floor.
        let depth = f.depth_at((side as f32 - 1.1) * CELL_SIZE, 3.5 * CELL_SIZE);
        assert!(depth > 4.0, "the sea over the void is only {depth} deep");
    }

    #[test]
    fn the_reflection_plane_follows_the_water_under_the_focus() {
        let f = pond();
        // Over the lake: its level.
        let level = f.reflection_plane(Vec3::new(6.5 * CELL_SIZE, 0.0, 6.5 * CELL_SIZE));
        assert!((level - 1.5).abs() < 1e-5, "{level}");
        // Over dry ground near it: the nearest water's level.
        let level = f.reflection_plane(Vec3::new(0.5, 0.0, 0.5));
        assert!((level - 1.5).abs() < 1e-5, "{level}");
        assert!(f.water_level_at(6.5 * CELL_SIZE, 6.5 * CELL_SIZE).is_some());
        assert!(f.water_level_at(0.5, 0.5).is_none());
    }

    /// An island in the open sea: the void (raw 0) around a sunken lake basin at 1.5.
    fn island() -> WaterField {
        let side = 20;
        let mut heights = vec![0u16; side * side];
        for y in 8..12 {
            for x in 8..12 {
                heights[y * side + x] = 100;
            }
        }
        let mut levels = Vec::new();
        for y in 7..13 {
            for x in 7..13 {
                levels.push((x, y, 1.5));
            }
        }
        WaterField::new(side, &heights, &levels, 0.0)
    }

    #[test]
    fn the_reflection_plane_is_the_body_the_view_sees() {
        let f = island();
        let down = Vec3::new(0.0, -1.0, 0.0);
        let right = Vec3::new(1.0, 0.0, 0.0);
        let up = Vec3::new(0.0, 0.0, 1.0);
        let lake_eye = Vec3::new(10.0 * CELL_SIZE, 5.0, 10.0 * CELL_SIZE);
        let level = f.reflection_plane_in_view(
            lake_eye,
            lake_eye - Vec3::Y.scale(5.0),
            down,
            right,
            up,
            0.25,
            0.25,
        );
        assert!((level - 1.5).abs() < 1e-5, "over the lake: {level}");
        let sea_eye = Vec3::new(2.0, 5.0, 2.0);
        let level = f.reflection_plane_in_view(
            sea_eye,
            Vec3::new(2.0, 0.0, 2.0),
            down,
            right,
            up,
            0.25,
            0.25,
        );
        assert!(level.abs() < 1e-5, "over the sea: {level}");
    }

    /// A coast where the sea and a lake share the frame: the ray grid's own noise (one view ray
    /// more or less as the camera moves a fraction) must not flip the mirror between the two
    /// bodies (ours, RENDER-01-26 - [`plane_with_hysteresis`]).
    #[test]
    fn the_mirror_plane_sticks_until_the_new_body_wins() {
        const SEA: f32 = 0.58;
        const LAKE: f32 = 26.0;
        let sea = [(SEA, 19u32), (LAKE, 17u32)];
        let lake_leads = [(SEA, 19), (LAKE, 20)];
        let lake_wins = [(SEA, 19), (LAKE, 25)];
        // No history: the plane with the most rays, ties keeping the field's first plane.
        assert_eq!(plane_with_hysteresis(&sea, None), Some(SEA));
        // The gently leading lake is not enough: the sea keeps the mirror.
        assert_eq!(plane_with_hysteresis(&lake_leads, Some(SEA)), Some(SEA));
        // A clear lead switches.
        assert_eq!(plane_with_hysteresis(&lake_wins, Some(SEA)), Some(LAKE));
        // And the same margin holds on the way back.
        assert_eq!(plane_with_hysteresis(&sea, Some(LAKE)), Some(LAKE));
        // A held plane with no rays of its own gives way at once.
        assert_eq!(plane_with_hysteresis(&lake_wins, Some(3.95)), Some(LAKE));
        let only_lake = [(LAKE, 4u32)];
        assert_eq!(plane_with_hysteresis(&only_lake, Some(SEA)), Some(LAKE));
        // No ray meets water: nothing to hold.
        let dry = [(SEA, 0), (LAKE, 0)];
        assert_eq!(plane_with_hysteresis(&dry, Some(LAKE)), None);
        assert_eq!(plane_with_hysteresis(&dry, None), None);
        // …and the frame's own rule round-trips through the plain winner.
        assert_eq!(plane_without_history(&sea, || SEA), SEA);
        assert_eq!(plane_without_history(&dry, || SEA), SEA);
    }

    #[test]
    fn a_crest_never_stands_above_the_ground_it_rests_on() {
        for i in 1..=400 {
            let depth = i as f32 * 0.01;
            let lift = shore_surface_lift(depth);
            assert!(
                lift < depth,
                "the surface stands over the ground at {depth}: {lift}"
            );
            assert!(
                depth - lift >= SHORE_CLEARANCE - 1e-6,
                "the clearance shrinks at {depth}: {}",
                depth - lift
            );
        }
        // Under the level the surface is below it, so no water crosses the waterline.
        assert!(shore_surface_lift(0.0) < 0.0);
        assert!(shore_surface_lift(-1.0) < -1.0);
        // The shader draws the same cut (the test is the invariant, the capture the look).
        let shader = wgsl::render_source();
        assert!(
            shader.contains("min(off.y, depth - SHORE_CLEARANCE)"),
            "the vertex stage must cut the surface under the ground"
        );
    }

    #[test]
    fn the_mirror_weight_fades_continuously() {
        // A matching plane and a near, upright pixel takes the whole mirror.
        assert!((mirror_weight(0.55, 0.55, 50.0, 1.0) - 1.0).abs() < 1e-6);
        // Another level gives way smoothly: no step anywhere across the transition.
        let mut last = mirror_weight(0.55, 0.55, 50.0, 1.0);
        let mut worst = 0.0f32;
        for i in 0..=1000 {
            let dl = 2.0 * i as f32 / 1000.0;
            let w = mirror_weight(0.55 + dl, 0.55, 50.0, 1.0);
            worst = worst.max((w - last).abs());
            last = w;
        }
        assert!(worst < 0.01, "the weight steps by {worst}");
        assert_eq!(mirror_weight(26.0, 0.55, 50.0, 1.0), 0.0);
        // Distance and a steep crest fade it, also continuously.
        assert_eq!(mirror_weight(0.55, 0.55, 2500.0, 1.0), 0.0);
        assert!(mirror_weight(0.55, 0.55, 1500.0, 1.0) < 0.5);
        assert_eq!(mirror_weight(0.55, 0.55, 50.0, 0.1), 0.0);
    }

    #[test]
    fn half_floats_round_trip_the_field_values() {
        assert_eq!(f16_bits(0.0), 0);
        assert_eq!(f16_bits(1.0), 0x3C00);
        assert_eq!(f16_bits(-2.0), 0xC000);
        assert_eq!(f16_bits(60.0), 0x5380);
        assert_eq!(f16_bits(1e9), 0x7BFF);
    }

    /// A lake by the open sea under a shallow camera: the view's ray grid must hold the **near**
    /// lake (many rows cross its plane just in front of the eye), not the far sea reached by two
    /// grazing rays (RENDER-01-26; the pre-water2 grid swung its rows into the sky instead, so
    /// on views like the game's own the lake's mirror died and the mirror chose the sea).
    #[test]
    fn the_ray_grid_holds_the_near_water_on_a_shallow_view() {
        // 48 x 48: the void (the open sea) above row 9, dry ground below row 31, and a large
        // lake basin (level 26) between rows 10..30.
        let side = 48;
        let mut heights = vec![3000u16; side * side];
        for y in 0..9 {
            for x in 0..side {
                heights[y * side + x] = 0;
            }
        }
        let mut levels = Vec::new();
        for y in 10..30 {
            for x in 16..36 {
                heights[y * side + x] = 2400;
                levels.push((x, y, 26.0));
            }
        }
        let f = WaterField::new(side, &heights, &levels, sea_level());
        // The camera looks north across the lake at the game's own shallow pitch (-10 degrees,
        // tangent 0.925 horizontal / 0.521 vertical at this aspect).
        let eye = Vec3::new(26.0 * CELL_SIZE, 44.0, 33.0 * CELL_SIZE);
        let forward = Vec3::new(0.0, -0.18, -0.98).normalize_or(Vec3::Y);
        // The view's basis as the camera builds it: right = up.cross(forward) (Vec3 Y up).
        let right = Vec3::Y.cross(forward);
        let up = forward.cross(right);
        let hits = f.reflection_plane_hits(eye, forward, right, up, 0.925, 0.521);
        let sea_hits = hits
            .iter()
            .find(|&&(l, _)| (l - sea_level()).abs() < 0.05)
            .map_or(0, |&(_, h)| h);
        let lake_hits = hits
            .iter()
            .find(|&&(l, _)| l == 26.0)
            .map_or(0, |&(_, h)| h);
        assert!(lake_hits >= 4, "the lake must be swept: {}", lake_hits);
        assert!(
            lake_hits > sea_hits,
            "the lake beats the sea: lake {lake_hits}, sea {sea_hits}"
        );
    }

    #[test]
    fn a_wading_figure_pushes_and_a_dry_one_does_not() {
        let f = pond();
        let window = SimWindow::around([8.0, 8.0]);
        let mut i = Interaction::default();
        let wet = Vec3::new(6.5 * CELL_SIZE, 1.0, 6.5 * CELL_SIZE);
        let dry = Vec3::new(0.5, 2.0, 0.5);
        assert_eq!(
            i.disturbances(&[(1, wet), (2, dry)], Some(&f), window, 0.0, 2)
                .len(),
            1
        );
        // Moving one unit in a tenth of a second: a strong downward push - and the travel
        // crosses the walk's stride, so the frame also plants a footstep (RENDER-01-20's
        // walkcycle 1.4 cells: half a cycle per plant).
        let moved = Vec3::new(wet.x + 1.0, wet.y, wet.z);
        let d = i.disturbances(&[(1, moved)], Some(&f), window, 0.1, 2);
        let wake = d.iter().find(|d| d.radius == 0.45).expect("the wake");
        assert!(wake.force < -15.0, "{}", wake.force);
        let foot = d
            .iter()
            .find(|d| d.radius == FOOTSTEP_RADIUS)
            .expect("the footstep");
        assert!(
            (foot.force - FOOTSTEP_IMPULSE * 60.0).abs() < 1e-3,
            "{}",
            foot.force
        );
        // A splash pushes for its share of the frame.
        i.splash(Splash {
            at: [6.0 * CELL_SIZE, 6.0 * CELL_SIZE],
            strength: 1.0,
            time: 0.1,
        });
        let d = i.disturbances(&[], Some(&f), window, 0.2, 2);
        assert_eq!(d.len(), 1);
        assert!(d[0].foam > 0.0);
        assert!((d[0].force - SPLASH_FORCE).abs() < 1e-3);
        // The last 0.02 s of its push fall into the next frame.
        let d = i.disturbances(&[], Some(&f), window, 0.3, 2);
        assert!(
            (d[0].force - SPLASH_FORCE * 0.2).abs() < 1e-2,
            "{}",
            d[0].force
        );
        let d = i.disturbances(&[], Some(&f), window, 0.4, 2);
        assert!(d.is_empty());
    }

    /// The footstep rhythm (the owner's round-33 finding): a figure wading at the walk's speed
    /// plants a foot every half walk cycle (`walkcycle` 1.4 cells - one plant every 0.98
    /// world units), and a standing one plants none.
    #[test]
    fn a_wading_walker_plants_a_footstep_every_stride() {
        let f = pond();
        let window = SimWindow::around([8.0, 8.0]);
        let mut i = Interaction::default();
        // Walking at 1.4 units/s through the basin: about a plant every 0.7 s.
        let at = |t: f32| Vec3::new(5.4 * CELL_SIZE + 1.4 * t, 1.0, 6.5 * CELL_SIZE);
        let mut plants: Vec<f32> = Vec::new();
        for k in 0..=180 {
            let t = k as f32 / 60.0;
            let d = i.disturbances(&[(1, at(t))], Some(&f), window, t, 2);
            if d.iter().any(|d| d.radius == FOOTSTEP_RADIUS) {
                plants.push(t);
            }
        }
        assert!(
            plants.len() >= 3,
            "only {} plants in 3 s: {plants:?}",
            plants.len()
        );
        // The rhythm is the stride's: the gap between plants is the stride over the speed.
        for pair in plants.windows(2) {
            let gap = pair[1] - pair[0];
            assert!(
                (gap - WALK_STRIDE / 1.4).abs() < 0.05,
                "the plants beat at {gap} s"
            );
        }
        // Standing still plants nothing (the bob alone).
        let still = Vec3::new(6.5 * CELL_SIZE, 1.0, 6.5 * CELL_SIZE);
        let mut i = Interaction::default();
        for k in 0..120 {
            let t = k as f32 / 60.0;
            let d = i.disturbances(&[(1, still)], Some(&f), window, t, 2);
            assert!(
                d.iter().all(|d| d.radius != FOOTSTEP_RADIUS),
                "a standing figure plants"
            );
        }
    }

    /// The wind trains' phases wrap continuously (the owner's round-33 clock finding): each
    /// phase's wrap at TAU is a whole turn of its own wave, so the crest the shader builds -
    /// `sin(d x + phase)` - never jumps across a wrap. The old build wrapped the shared phase
    /// and multiplied the wrap by the second wave's irrational speed, a jump of 0.618 turns.
    #[test]
    fn the_wind_trains_phases_wrap_without_a_jump() {
        let tau = std::f32::consts::TAU;
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        for k in 0..12 {
            // Across every 10 s boundary (the data's SetWaves speed 0.1 wraps the beat there).
            let t = (k * 10 + 10) as f32 - 0.001;
            let [a1, a2] = swell_phases(t);
            let [b1, b2] = swell_phases(t + 0.002);
            for (a, b) in [(a1, b1), (a2, b2)] {
                assert!(near(a.sin(), b.sin()), "the phase jumps at {t}: {a} -> {b}");
                // The phase stays a fraction of a turn (the wrap's own range).
                assert!((0.0..=tau).contains(&a) && (0.0..=tau).contains(&b));
            }
        }
        // And the second train's rate is the irrational ratio's, so the two never loop
        // together (RENDER-01-23 kept).
        let [p1, p2] = swell_phases(1.0);
        let rate = (p2 as f64) / (f64::from(p1.max(1e-3)));
        assert!(
            (rate - WIND_TRAIN_SPEED_RATIO).abs() < 0.01 || p1.abs() < 1e-3,
            "{rate}"
        );
    }

    /// SF2-RENDER-WATER (render30): a scene's water bodies give the fluid field its cells. A
    /// lake's part counts at its own height; a **sea** part only counts when the scene gives it
    /// its own surface (`Material::water_level`) - SF1's sea is the camera-following grid and has
    /// no submesh to read, so a sea material without a level adds nothing (and must not be read
    /// at the submesh's arbitrary heights).
    #[test]
    fn the_field_reads_a_sea_surface_only_where_the_scene_gives_one() {
        let quad = |y: f32, x0: f32| {
            [
                Vertex {
                    position: [x0, y, 0.0],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                },
                Vertex {
                    position: [x0 + CELL_SIZE, y, 0.0],
                    normal: [0.0, 1.0, 0.0],
                    uv: [1.0, 0.0],
                },
                Vertex {
                    position: [x0 + CELL_SIZE, y, CELL_SIZE],
                    normal: [0.0, 1.0, 0.0],
                    uv: [1.0, 1.0],
                },
                Vertex {
                    position: [x0, y, CELL_SIZE],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 1.0],
                },
            ]
        };
        let mut vertices = Vec::new();
        vertices.extend(quad(3.0, 0.0));
        vertices.extend(quad(5.0, 2.0 * CELL_SIZE));
        let mut scene = Scene::empty();
        scene.materials.push(Material {
            shading: Shading::Water(WaterBody::Sea),
            water_level: Some(3.0),
            ..Material::flat(None, [0.0; 4])
        });
        scene.materials.push(Material {
            shading: Shading::Water(WaterBody::Sea),
            water_level: None,
            ..Material::flat(None, [0.0; 4])
        });
        scene.materials.push(Material {
            shading: Shading::Water(WaterBody::Lake),
            ..Material::flat(None, [0.0; 4])
        });
        let mut mesh = Mesh {
            name: "waters".to_string(),
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
            submeshes: vec![
                SubMeshRange {
                    first_index: 0,
                    index_count: 6,
                    material: 0,
                },
                SubMeshRange {
                    first_index: 6,
                    index_count: 6,
                    material: 1,
                },
            ],
            skin: None,
        };
        scene.meshes.push(mesh.clone().into());
        let cells = water_cells(&scene);
        assert_eq!(cells, vec![(0, 0, 3.0)], "the sea body at its own level");

        // A sea without a level adds nothing; the same submesh as a lake does.
        mesh.submeshes[0].material = 1;
        scene.meshes.clear();
        scene.meshes.push(mesh.clone().into());
        assert!(
            water_cells(&scene).is_empty(),
            "SF1's sea has no submesh of its own: {cells:?}"
        );
        mesh.submeshes[0].material = 2;
        scene.meshes.clear();
        scene.meshes.push(mesh.into());
        assert_eq!(water_cells(&scene), vec![(0, 0, 3.0)]);
    }
}
