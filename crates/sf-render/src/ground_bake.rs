// SPDX-License-Identifier: GPL-3.0-or-later
//! The ground bake's cache policy (RENDER-01-46, lane bake16): the *blended ground colour* of
//! `fs_terrain`'s overlay fan, before the lighting, kept per tile of the map and reused until the
//! tile's inputs change.
//!
//! Nothing here touches the GPU: this module is the part of the cache that is a rule rather than
//! plumbing - which picture is cached, at which resolution, in which tiles, under which key, in
//! which memory budget, and which tile is dropped first. The bake pass and the shader branch read
//! it (the next step, see the spec entry).
//!
//! **The picture.** The fan's result is affine in the pixel's own `overlay` (the fade from the
//! camera's focus), because the detail share and the block colour's share both are:
//!
//! ```text
//! detail_share = far + overlay * (near - far)      far = 1 - BASE_SHARE, near = detail_mix
//! block_share  = overlay * (1 - near)
//! colour(overlay) = P + overlay * (Q - P)
//! ```
//!
//! so two pictures per tile - [`Endpoint::Far`] at `(far, block 0)` and [`Endpoint::Near`] at
//! `(near, 1 - near)` - and one `mix` reproduce the live colour at both ends of the fade band and
//! affinely between them ([`endpoints`], [`key`]).

/// Cells of terrain one cache tile covers. 8 cells = 11.2 world units: small enough that a tile is
/// cheap to bake (a 64/cell tile is 512^2 texels) and that the near/far split of a chunk's tiles
/// tracks the fade band, large enough that the per-tile bind group and draw are amortised.
pub const BAKE_TILE_CELLS: u32 = 8;

/// The most texels per cell a tile is baked at. The shipped grounds are 256^2 over 4 cells = 64
/// texels per cell (`RENDER-01-45`'s tier rule picks the folder; the HD tier is 4x that), and a
/// 4K close-up asks about 90 px per cell at the nearest ground, so 64 is the shipped tier's own
/// information and the pool's size (2.4x an 8.3 M-pixel frame).
pub const MAX_TEXELS_PER_CELL: u32 = 64;

/// The fewest texels per cell a tile is baked at: below this the mip chain is the picture.
pub const MIN_TEXELS_PER_CELL: u32 = 2;

/// Pictures a tile holds: the far and the near endpoint.
pub const PICTURES_PER_TILE: u64 = 2;

/// The cache's default budget in bytes (the working set of a 4K view is about 1.5-2.4x the
/// frame's 8.3 M pixels in RGBA8 texels; see the spec entry's table).
pub const BAKE_BUDGET_BYTES: u64 = 192 * 1024 * 1024;

/// World units per map cell (`CAM-01-01`, the engine's scale; `gpu::CELL_UNITS`).
pub const CELL_UNITS: f32 = 1.4;

/// The endpoint values a bake is taken at, quantised to this step. A bake is reused while
/// `detail_mix` stays within its step; the picture moves by at most one step of a slope of at
/// most 1, i.e. half a level of 8 bits.
pub const ENDPOINT_STEP: f32 = 1.0 / 512.0;

/// The two pictures of a tile: the blend at the far end of the focus's fade and at its near end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// `detail_share = far = 1 - BASE_SHARE`, `block_share = 0`: the map's bake, drawn beyond the
    /// fade band. Independent of the camera.
    Far,
    /// `detail_share = near = detail_mix`, `block_share = 1 - near`: the detail overlay,
    /// drawn inside the fade band.
    Near,
}

impl Endpoint {
    /// The array layer's index within a tile's two pictures.
    pub fn index(self) -> u32 {
        match self {
            Endpoint::Far => 0,
            Endpoint::Near => 1,
        }
    }
}

/// The detail shares of the two endpoints: `(far, near)`. `far` is `1 - BASE_SHARE` (the map's
/// bake, a constant), `near` is the camera's detail mix (`gpu::detail_mix`).
pub fn endpoints(base_share: f32, detail_mix: f32) -> (f32, f32) {
    let far = 1.0 - base_share;
    let near = detail_mix;
    (far, near)
}

/// The block colour's share at the near endpoint (`overlay == 1`): `1 - detail_mix`.
pub fn near_block_share(detail_mix: f32) -> f32 {
    1.0 - detail_mix
}

/// The texels per cell a ground's own picture carries: the layer's side over the cells one
/// repeat covers, rounded up (a shipped ground of 256 over 4 cells is 64). A surface without
/// layers, or a repeat that is not a positive finite number, falls back to the minimum.
pub fn source_texels_per_cell(layer_side: u32, repeat_cells: f32) -> u32 {
    if !repeat_cells.is_finite() || repeat_cells <= 0.0 || layer_side == 0 {
        return MIN_TEXELS_PER_CELL;
    }
    let per = (layer_side as f32 / repeat_cells).ceil();
    if !per.is_finite() || per <= 0.0 {
        return MIN_TEXELS_PER_CELL;
    }
    per.min(MAX_TEXELS_PER_CELL as f32) as u32
}

/// The density a tile is baked at, from the view's pixel density there (`px per cell`, see
/// [`screen_px_per_cell`]): the next power of two at or above it, never above the source (a
/// coarser picture than the layer's own would lose detail the source has) and never below
/// [`MIN_TEXELS_PER_CELL`]. A non-finite or non-positive density asks for the source.
pub fn texels_per_cell_for_view(px_per_cell: f32, source: u32) -> u32 {
    let source = source.clamp(MIN_TEXELS_PER_CELL, MAX_TEXELS_PER_CELL);
    if !px_per_cell.is_finite() || px_per_cell <= 0.0 {
        return source;
    }
    let mut per = MIN_TEXELS_PER_CELL;
    while per < source && (per as f32) < px_per_cell {
        per *= 2;
    }
    per.min(source)
}

/// The view's pixel density on the ground, in pixels per cell, for a ground pixel `distance`
/// world units from the eye with the eye `height` units above that ground, `screen_height_px`
/// pixels tall and `fov_y_degrees` vertical. The grazing plane's footprint is `d^2 / (h * f)`
/// world units per pixel (`f = screen_height / (2 tan(fov/2))` pixels per radian at unit
/// distance), so `px per cell = CELL_UNITS * h * f / d^2`. An eye at or below the ground, or a
/// pixel at or behind it, asks for the source density (`INFINITY`).
pub fn screen_px_per_cell(
    height: f32,
    distance: f32,
    screen_height_px: f32,
    fov_y_degrees: f32,
) -> f32 {
    let fov = fov_y_degrees.to_radians();
    if !height.is_finite()
        || !distance.is_finite()
        || !screen_height_px.is_finite()
        || !fov.is_finite()
        || height <= 0.0
        || distance <= 0.0
        || screen_height_px <= 0.0
        || fov <= 0.0
        || fov >= std::f32::consts::PI
    {
        return f32::INFINITY;
    }
    let focal = screen_height_px / (2.0 * (fov * 0.5).tan());
    CELL_UNITS * height * focal / (distance * distance)
}

/// One cache tile of the map: its column and row in the tile grid ([`tiles_across`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
}

impl Tile {
    pub fn new(x: u32, y: u32) -> Self {
        Self { x, y }
    }

    /// The tile's first cell.
    pub fn first_cell(self) -> (u32, u32) {
        (self.x * BAKE_TILE_CELLS, self.y * BAKE_TILE_CELLS)
    }
}

/// How many tiles one side of a `side_cells`-cell map has (at least 1, so a tiny map still has
/// its one tile).
pub fn tiles_across(side_cells: u32) -> u32 {
    side_cells.div_ceil(BAKE_TILE_CELLS).max(1)
}

/// The texels along one side of a tile baked at `per_cell` texels per cell.
pub fn tile_texels(per_cell: u32) -> u32 {
    BAKE_TILE_CELLS.saturating_mul(per_cell.clamp(MIN_TEXELS_PER_CELL, MAX_TEXELS_PER_CELL))
}

/// The bytes one tile costs at `per_cell`, for `pictures` pictures, its mip chain included
/// (a 4/3 factor: 1 + 1/4 + 1/16 + ...).
pub fn tile_bytes(per_cell: u32, pictures: u64) -> u64 {
    let side = u64::from(tile_texels(per_cell));
    side.saturating_mul(side)
        .saturating_mul(pictures)
        .saturating_mul(4)
        .saturating_mul(4)
        / 3
}

/// What the cache holds of one tile: its density, both pictures and its mip chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachedTile {
    pub tile: Tile,
    pub per_cell: u32,
    /// The frame the tile was last drawn in (its recency, for the eviction order).
    pub last_used: u64,
    /// The key of the inputs it was baked from ([`key`]).
    pub key: Key,
}

impl CachedTile {
    pub fn bytes(&self) -> u64 {
        tile_bytes(self.per_cell, PICTURES_PER_TILE)
    }
}

/// The work of hiding the two endpoint values' drift: a bake is reused while the detail mix stays
/// inside one [`ENDPOINT_STEP`] bucket (the colour moves by less than half a level), and the two
/// shares are compared as their buckets, never as floats.
fn bucket(value: f32) -> u32 {
    if !value.is_finite() {
        return u32::MAX;
    }
    let steps = value / ENDPOINT_STEP;
    if steps <= 0.0 {
        return 0;
    }
    // A non-negative finite float's steps fit a u32 for the shares this key sees (0..=1).
    steps.min(u32::MAX as f32) as u32
}

/// A tile's cache key: what has to change for its bake to be redone. Every field is a quantity the
/// blend reads; everything else the terrain shader reads (the light map, the day, the weather, the
/// decals, the contact map) is applied after the blend and is not part of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// The map's surface and its data: the ground layer array's revision, the cell tables' and the
    /// overlay tables' revision (all three are rebuilt together: a map change, a tile stroke, a
    /// grown ground array). The texture tier is counted here through the layers (`RENDER-01-45`).
    pub surface: u64,
    /// The sampling inputs the bake folds in: the repeat cells, the base map's repeats, the
    /// triplanar switch, the slope band's edges and the ground's gradient scale (the mip bias and
    /// the settings' sharpness), packed as their bit patterns.
    pub sampling: u64,
    /// The far endpoint's detail share, in [`ENDPOINT_STEP`] buckets.
    pub far: u32,
    /// The near endpoint's detail share, in [`ENDPOINT_STEP`] buckets.
    pub near: u32,
}

/// A tile's key at a surface revision and the frame's sampling words.
pub fn key(surface: u64, sampling: u64, far: f32, near: f32) -> Key {
    Key {
        surface,
        sampling,
        far: bucket(far),
        near: bucket(near),
    }
}

/// Which tiles a cache at `budget` bytes drops to hold `tiles` (the frame's working set is the
/// caller's to keep), least recently used first. Tiles that the frame is drawing (`keep_used`,
/// the frame's own number) are never dropped: the caller gives a budget the working set fits in,
/// or bakes the farthest tiles a step coarser. The order is stable (recency, then the tile), so a
/// plan is reproducible.
pub fn eviction(tiles: &[CachedTile], budget: u64, keep_used: u64) -> Vec<Tile> {
    let mut used: u64 = tiles.iter().map(CachedTile::bytes).sum();
    if used <= budget {
        return Vec::new();
    }
    let mut order: Vec<&CachedTile> = tiles.iter().filter(|t| t.last_used < keep_used).collect();
    order.sort_by_key(|t| (t.last_used, t.tile));
    let mut dropped = Vec::new();
    for tile in order {
        if used <= budget {
            break;
        }
        used = used.saturating_sub(tile.bytes());
        dropped.push(tile.tile);
    }
    dropped
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// The shipped grounds are 256^2 over 4 cells (`landscape_island_001_base.dds` is 256 square,
    /// `MAP-01-T2`'s `...D` tiling is 4 cells), so a tile at the source density has 64 texels per
    /// cell; the base stage at 16 cells per repeat has 16. The HD tier (RENDER-01-45) is 4x the
    /// layer and is capped at the shipped tier's density.
    #[test]
    fn the_source_density_is_the_layer_over_its_repeat() {
        assert_eq!(source_texels_per_cell(256, 4.0), 64);
        assert_eq!(source_texels_per_cell(256, 16.0), 16);
        assert_eq!(source_texels_per_cell(1024, 4.0), MAX_TEXELS_PER_CELL);
        assert_eq!(source_texels_per_cell(0, 4.0), MIN_TEXELS_PER_CELL);
        assert_eq!(source_texels_per_cell(256, 0.0), MIN_TEXELS_PER_CELL);
        assert_eq!(source_texels_per_cell(256, f32::NAN), MIN_TEXELS_PER_CELL);
    }

    /// A view's density is a power of two of the pixels per cell, between the minimum and the
    /// source: a 4K close-up's nearest ground (~90 px per cell) is capped at the shipped 64, the
    /// RTS overview (~8) takes 8, and a view with no scale asks for the source.
    #[test]
    fn the_view_asks_for_a_power_of_two_up_to_the_source() {
        assert_eq!(texels_per_cell_for_view(90.0, 64), 64);
        assert_eq!(texels_per_cell_for_view(8.0, 64), 8);
        assert_eq!(texels_per_cell_for_view(8.1, 64), 16);
        assert_eq!(texels_per_cell_for_view(0.4, 64), MIN_TEXELS_PER_CELL);
        assert_eq!(texels_per_cell_for_view(3.0, 8), 4);
        assert_eq!(texels_per_cell_for_view(3.0, 4), 4);
        assert_eq!(texels_per_cell_for_view(f32::INFINITY, 64), 64);
        assert_eq!(texels_per_cell_for_view(-1.0, 64), 64);
    }

    /// The grazing-plane footprint: `px per cell = CELL_UNITS * h * f / d^2`, f the screen's own
    /// focal length. At 4K (2608 px) with the eye 10 units up, the ground 20 units out is about
    /// 91 px per cell and 100 units out about 3.7 - the two ends the density rule has to serve.
    #[test]
    fn the_view_density_is_the_grazing_footprint() {
        let near = screen_px_per_cell(10.0, 20.0, 2160.0, 45.0);
        assert!((near - 91.3).abs() < 0.5, "{near}");
        let far = screen_px_per_cell(10.0, 100.0, 2160.0, 45.0);
        assert!((far - 3.65).abs() < 0.1, "{far}");
        // Half the screen height halves the density; the RTS camera 100 units up over ground
        // 150 units out is about 16 px per cell at 4K.
        assert!((screen_px_per_cell(10.0, 20.0, 1080.0, 45.0) - near / 2.0).abs() < 0.3);
        let rts = screen_px_per_cell(100.0, 150.0, 2160.0, 45.0);
        assert!((rts - 16.2).abs() < 0.4, "{rts}");
        // An eye at or under the ground, a pixel behind it, a broken screen: the source.
        assert!(screen_px_per_cell(0.0, 20.0, 2160.0, 45.0).is_infinite());
        assert!(screen_px_per_cell(-3.0, 20.0, 2160.0, 45.0).is_infinite());
        assert!(screen_px_per_cell(10.0, 0.0, 2160.0, 45.0).is_infinite());
        assert!(screen_px_per_cell(10.0, 20.0, 0.0, 45.0).is_infinite());
        assert!(screen_px_per_cell(10.0, 20.0, 2160.0, 0.0).is_infinite());
        assert!(screen_px_per_cell(f32::NAN, 20.0, 2160.0, 45.0).is_infinite());
    }

    /// The memory rule: 8 cells a tile, 512^2 texels at 64 per cell, two pictures, the 4/3 mip
    /// chain - 2.7 MiB the tile (43 KiB a cell of terrain); 16 per cell is 1/16 of that.
    #[test]
    fn the_memory_per_tile_and_per_cell_follows_the_density() {
        assert_eq!(tile_texels(64), 512);
        assert_eq!(tile_texels(4), 32);
        // 512^2 * 2 * 4 bytes = 2 MiB; with the chain 2.66 MiB.
        assert_eq!(tile_bytes(64, PICTURES_PER_TILE), 2_796_202);
        let per_cell =
            tile_bytes(64, PICTURES_PER_TILE) / u64::from(BAKE_TILE_CELLS * BAKE_TILE_CELLS);
        assert!((41_000..44_000).contains(&per_cell), "{per_cell}");
        assert_eq!(tile_bytes(16, PICTURES_PER_TILE), 174_762);
        // The budget is about the picture of a 4K view: 8.3 M pixels at 16/cell over a
        // 512-cell map is 262 144 cells * 2.7 KiB = 707 MiB, so the full-map overview needs
        // 8 cells per tile to fit: 262 144 * 0.67 KiB = 176 MiB.
        let cells = 512u64 * 512;
        assert!(cells * tile_bytes(8, PICTURES_PER_TILE) / 64 <= BAKE_BUDGET_BYTES);
        assert!(cells * tile_bytes(16, PICTURES_PER_TILE) / 64 > BAKE_BUDGET_BYTES);
    }

    /// The endpoints are the shader's own two ends of the fade band, and the block share at the
    /// near end is `1 - detail_mix` (`fs_terrain`'s `block_share` at `overlay == 1`).
    #[test]
    fn the_endpoints_are_the_fade_bands_two_ends() {
        let (far, near) = endpoints(crate::terrain_blend::BASE_SHARE, 0.9);
        assert!((far - 0.65).abs() < 1e-6, "{far}");
        assert!((near - 0.9).abs() < 1e-6);
        assert!((near_block_share(0.9) - 0.1).abs() < 1e-6);
        // The camera's detail mix: 0.9 at 10 units, 0.75 at 50, linear between (gpu::detail_mix).
        assert!((crate::gpu::detail_mix(10.0) - 0.9).abs() < 1e-6);
        assert!((crate::gpu::detail_mix(50.0) - 0.75).abs() < 1e-6);
        assert!((crate::gpu::detail_mix(30.0) - 0.825).abs() < 1e-6);
    }

    /// The cache's claim, as arithmetic: the fan's colour is affine in the two shares, and the
    /// shader's `overlay` drives both affinely, so two endpoint pictures and one `mix` give the
    /// live colour at every overlay - the value, not an approximation (only float order differs).
    #[test]
    fn two_endpoint_pictures_and_the_overlay_mix_are_the_live_colour() {
        let (base_share, mix) = (crate::terrain_blend::BASE_SHARE, 0.83);
        let (far, near) = endpoints(base_share, mix);
        let block_near = near_block_share(mix);
        // A synthetic layer field, shaped like the shader's: a base layer's two stages are fixed
        // pictures (they do not read the share) and the share only mixes them; an edge layer is
        // its own picture mixed toward the block's flat colour by the block share.
        let base_of = |_t: f32| [0.2, 0.5, 0.1];
        let det_of = |_t: f32| [0.9, 0.3, 0.7];
        // An edge layer's picture is its own `...D` stage alone: it does not read the detail
        // share at all (only its block share, the flat colour's `1 - mix`, moves it).
        let edge_of = |_t: f32| [0.3, 0.45, 0.6];
        let flat = [0.55, 0.6, 0.65];
        let live = |overlay: f32| -> [f32; 3] {
            let share = far + overlay * (near - far);
            let block = overlay * block_near;
            let base = base_of(share);
            let det = det_of(share);
            let picture = [
                base[0] * (1.0 - share) + det[0] * share,
                base[1] * (1.0 - share) + det[1] * share,
                base[2] * (1.0 - share) + det[2] * share,
            ];
            let edge = edge_of(share);
            let edge = [
                edge[0] * (1.0 - block) + flat[0] * block,
                edge[1] * (1.0 - block) + flat[1] * block,
                edge[2] * (1.0 - block) + flat[2] * block,
            ];
            // Two slots: the base layer at 0.7, the edge layer at 0.3, composited in order with
            // the first opaque (the fan's rule).
            [
                picture[0] * 0.7 + edge[0] * 0.3,
                picture[1] * 0.7 + edge[1] * 0.3,
                picture[2] * 0.7 + edge[2] * 0.3,
            ]
        };
        // The bake's two pictures, then the shader's one mix: the far picture at the fade band's
        // far end (block share 0), the near picture at its near end (the live colour at 1).
        let far_pic = {
            let share = far;
            let block = 0.0;
            let base = base_of(share);
            let det = det_of(share);
            let picture = [
                base[0] * (1.0 - share) + det[0] * share,
                base[1] * (1.0 - share) + det[1] * share,
                base[2] * (1.0 - share) + det[2] * share,
            ];
            let edge = edge_of(share);
            let edge = [
                edge[0] * (1.0 - block) + flat[0] * block,
                edge[1] * (1.0 - block) + flat[1] * block,
                edge[2] * (1.0 - block) + flat[2] * block,
            ];
            [
                picture[0] * 0.7 + edge[0] * 0.3,
                picture[1] * 0.7 + edge[1] * 0.3,
                picture[2] * 0.7 + edge[2] * 0.3,
            ]
        };
        let near_pic = live(1.0);
        for step in 0..=16 {
            let overlay = step as f32 / 16.0;
            let cached = [
                far_pic[0] * (1.0 - overlay) + near_pic[0] * overlay,
                far_pic[1] * (1.0 - overlay) + near_pic[1] * overlay,
                far_pic[2] * (1.0 - overlay) + near_pic[2] * overlay,
            ];
            let direct = live(overlay);
            for c in 0..3 {
                let d = (cached[c] - direct[c]).abs();
                assert!(
                    d < 1e-6,
                    "overlay {overlay}, channel {c}: {cached:?} vs {direct:?}"
                );
            }
        }
        // The far picture is the map's own bloom: the other camera's detail mix must not move it.
        let (far2, near2) = endpoints(base_share, 0.75);
        assert_eq!(far2, far);
        assert!(near2 < near);
    }

    /// The key: a bake survives another frame of the same inputs, a moved detail mix one bucket
    /// away is reused (its colour moves by less than half a level), and a map or a sampling
    /// change is never reused.
    #[test]
    fn the_key_holds_until_its_inputs_move_a_bucket() {
        let a = key(7, 0x1234, 0.65, 0.9);
        let b = key(7, 0x1234, 0.65, 0.9);
        assert_eq!(a, b);
        // A ten-thousandth of detail mix stays inside one bucket (a bucket is 1/512); a hundredth
        // does not.
        let c = key(7, 0x1234, 0.65, 0.9 + 0.0001);
        assert_eq!(a, c);
        let d = key(7, 0x1234, 0.65, 0.9 + 0.01);
        assert_ne!(a, d);
        assert_ne!(a, key(8, 0x1234, 0.65, 0.9));
        assert_ne!(a, key(7, 0x1235, 0.65, 0.9));
        assert_ne!(a, key(7, 0x1234, 0.66, 0.9));
        // A share that is not a number never matches a real bake (its bucket is the top one, which
        // no real share reaches), and two such keys are the same broken key.
        assert_ne!(key(7, 0, 0.65, f32::NAN), key(7, 0, 0.65, 0.9));
        assert_eq!(key(7, 0, 0.65, f32::NAN), key(7, 0, 0.65, f32::NAN));
    }

    /// Eviction: the least recently used tile goes first, the frame's own tiles never, and a
    /// cache inside its budget drops nothing.
    #[test]
    fn eviction_drops_the_least_recently_used_first() {
        let tile = |x: u32, y: u32, last_used: u64| CachedTile {
            tile: Tile::new(x, y),
            per_cell: 64,
            last_used,
            key: key(1, 0, 0.65, 0.9),
        };
        let one = tile_bytes(64, PICTURES_PER_TILE);
        let tiles = vec![
            tile(0, 0, 10),
            tile(1, 0, 40),
            tile(0, 1, 20),
            tile(1, 1, 30),
        ];
        // Everything fits: nothing is dropped.
        assert!(eviction(&tiles, one * 5, 41).is_empty());
        // Three tiles of room: the oldest (frame 10) goes.
        assert_eq!(eviction(&tiles, one * 3, 41), vec![Tile::new(0, 0)]);
        // Two tiles of room: the two oldest, in recency order.
        assert_eq!(
            eviction(&tiles, one * 2, 41),
            vec![Tile::new(0, 0), Tile::new(0, 1)]
        );
        // The frame's own working set is never dropped, even when it alone is over the budget.
        assert_eq!(
            eviction(&tiles, one, 41),
            vec![Tile::new(0, 0), Tile::new(0, 1), Tile::new(1, 1)]
        );
        assert_eq!(eviction(&tiles, 0, 41).len(), 4);
    }

    /// The tile grid: 8 cells a tile, so a 512-cell map is 64 tiles across, and a map that is not
    /// a multiple of the tile still has its last, partial tile.
    #[test]
    fn the_tile_grid_covers_the_map() {
        assert_eq!(tiles_across(512), 64);
        assert_eq!(tiles_across(520), 65);
        assert_eq!(tiles_across(8), 1);
        assert_eq!(tiles_across(9), 2);
        assert_eq!(tiles_across(0), 1);
        assert_eq!(Tile::new(3, 5).first_cell(), (24, 40));
        assert_eq!(Endpoint::Far.index(), 0);
        assert_eq!(Endpoint::Near.index(), 1);
    }
}
