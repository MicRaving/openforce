// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's climate read from its **tile data** (RENDER-09-06, ours): the share of the map's
//! cells whose ground is lava, snow/ice or anything else, counted over the whole map (and, for
//! the report, over a coarse grid of regions), never from a single cell.
//!
//! The owner's rule: a map or an area with much lava never rains; an area with much snow only
//! snows; rain starts only very occasionally and only where it is suitable. The palette
//! classifier (RENDER-03-09, `weather::Climate::from_grounds`) reads the ground *names* the map
//! paints itself with, weighted by their share — that is the right measure for a map, but a map
//! can carry a lava field in a corner and a snowfield on a hill, and the weather of one region
//! is not the weather of the other. This module counts the cells themselves: every map cell's
//! tile names its grounds (`sf_render::tile_mix`), each ground falls into one of three classes
//! by its name (lava, snow, other), and the shares decide.
//!
//! The thresholds are ours (the engine has no such rule; the shipped weather roulette `0x2C`
//! is per map and names no ground — RENDER-03-14):
//!
//! * a map is **lava** at [`LAVA_SHARE`] of its cells (a lava field that big names the map: The
//!   Rift's cells carry 0.176 lava grounds and its roulette is the Lavafog's);
//! * a map is **snow** at [`SNOW_SHARE`] of its cells (Icegate Marsh's cells carry 0.147 snow
//!   and glaciers; the plain grass maps carry none);
//! * between the two, the larger share wins; under both, the map is temperate.
//!
//! The per-region grid ([`REGIONS`] x [`REGIONS`] blocks) is reported so the review can see
//! where a map's lava or snow sits; the weather gate itself is the map's own class (a storm
//! covers a whole map, and the particles the rain pass draws are the camera's own volume).
//!
//! Pure data: no device, no clock, no RNG.

use std::collections::BTreeMap;

/// The share of a map's cells that makes it a lava map (ours).
pub const LAVA_SHARE: f32 = 0.15;
/// The share that makes it a snow map (ours).
pub const SNOW_SHARE: f32 = 0.10;
/// The regions the map is reported over, per side (ours).
pub const REGIONS: usize = 8;

/// A ground's class by its lowercased name (ours; the words are the palette's own, as
/// `weather::Climate` reads them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GroundClass {
    /// Lava, magma, ash, volcanic rock, embers — a place that never rains.
    Lava,
    /// Snow, ice, frost, glaciers — a place that only snows.
    Snow,
    /// Everything else: grass, stone, mud, sand, path.
    Other,
}

/// The words that name a lava ground (ours; `weather::Climate`'s hot set).
const LAVA_WORDS: [&str; 7] = ["lava", "magma", "ash", "volcan", "ember", "coal", "fire"];
/// The words that name a snowy ground (ours; `weather::Climate`'s snow set).
const SNOW_WORDS: [&str; 5] = ["snow", "ice", "frost", "wint", "glacier"];

impl GroundClass {
    /// The class of a ground name (lowercased; the lava words win over the snow words, so a
    /// "lava ice" reads as lava).
    pub fn of_name(name: &str) -> Self {
        let name = name.to_ascii_lowercase();
        if LAVA_WORDS.iter().any(|w| name.contains(w)) {
            GroundClass::Lava
        } else if SNOW_WORDS.iter().any(|w| name.contains(w)) {
            GroundClass::Snow
        } else {
            GroundClass::Other
        }
    }
}

/// The map's climate from its cells (ours, RENDER-09-06).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileClimate {
    /// The share of the map's cells whose ground is lava, `0..1`.
    pub lava: f32,
    /// The share whose ground is snow or ice, `0..1`.
    pub snow: f32,
    /// The share of the map's cells that carry any textured ground at all (the denominator;
    /// the map's border and its water are not ground).
    pub ground: f32,
}

/// The class the shares decide (ours).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileClass {
    /// Much lava: no rain, no snow.
    Lava,
    /// Much snow: snow only.
    Snow,
    /// Ordinary ground: rain, storms and snow (where the palette allows it) may fall.
    Temperate,
}

impl TileClimate {
    /// The climate of a map's cells: `classes` is one [`GroundClass`] per cell (row-major,
    /// `side * side`), `None` for a cell without ground.
    pub fn from_cells(classes: &[Option<GroundClass>], side: usize) -> Self {
        let cells = side.saturating_mul(side).max(1);
        let mut lava = 0usize;
        let mut snow = 0usize;
        let mut ground = 0usize;
        for class in classes.iter().take(cells).flatten() {
            ground += 1;
            match class {
                GroundClass::Lava => lava += 1,
                GroundClass::Snow => snow += 1,
                GroundClass::Other => {}
            }
        }
        let total = cells as f32;
        TileClimate {
            lava: lava as f32 / total,
            snow: snow as f32 / total,
            ground: ground as f32 / total,
        }
    }

    /// The class the shares decide: lava at [`LAVA_SHARE`], snow at [`SNOW_SHARE`], the larger
    /// of the two where both pass, temperate under both.
    pub fn class(self) -> TileClass {
        let lava = self.lava >= LAVA_SHARE;
        let snow = self.snow >= SNOW_SHARE;
        match (lava, snow) {
            (true, true) if self.snow > self.lava => TileClass::Snow,
            (true, _) => TileClass::Lava,
            (_, true) => TileClass::Snow,
            _ => TileClass::Temperate,
        }
    }

    /// The region shares: `REGIONS * REGIONS` blocks of the map, each `(lava, snow)` over the
    /// block's own cells (the report's view of where the lava or the snow sits).
    pub fn regions(&self, classes: &[Option<GroundClass>], side: usize) -> Vec<(f32, f32)> {
        let mut out = Vec::with_capacity(REGIONS * REGIONS);
        if side == 0 {
            return out;
        }
        let span = side.div_ceil(REGIONS);
        for by in 0..REGIONS {
            for bx in 0..REGIONS {
                let (mut lava, mut snow, mut total) = (0usize, 0usize, 0usize);
                for y in (by * span)..((by + 1) * span).min(side) {
                    for x in (bx * span)..((bx + 1) * span).min(side) {
                        total += 1;
                        match classes.get(y * side + x).copied().flatten() {
                            Some(GroundClass::Lava) => lava += 1,
                            Some(GroundClass::Snow) => snow += 1,
                            _ => {}
                        }
                    }
                }
                let total = total.max(1) as f32;
                out.push((lava as f32 / total, snow as f32 / total));
            }
        }
        out
    }

    /// The report line the scene's notes carry (`sfkit verify`, the scenario log).
    pub fn note(self, regions: &[(f32, f32)]) -> String {
        let hottest = regions.iter().map(|(l, _)| *l).fold(0.0f32, f32::max);
        let coldest = regions.iter().map(|(_, s)| *s).fold(0.0f32, f32::max);
        format!(
            "tiles: {:?}, lava {:.3}, snow {:.3}, ground {:.3}; the hottest region {:.2}, \
             the coldest {:.2}",
            self.class(),
            self.lava,
            self.snow,
            self.ground,
            hottest,
            coldest
        )
    }
}

/// One map cell's ground class from its tile's mix: the class of the ground with the largest
/// share (a tie takes the lava, then the snow — the cautious side), `None` for a cell without
/// any landscape ground (a flat stand-in is the map's border, not a ground).
pub fn cell_class(mix: &[(String, f32)]) -> Option<GroundClass> {
    let mut best: Option<(GroundClass, f32)> = None;
    for (name, share) in mix {
        let class = GroundClass::of_name(name);
        let better = match best {
            None => true,
            Some((have, weight)) => {
                *share > weight + 1e-6 || ((*share - weight).abs() <= 1e-6 && class < have)
            }
        };
        if better {
            best = Some((class, *share));
        }
    }
    best.map(|(class, _)| class)
}

/// The classes of every cell of a map whose tile ids are `tiles` (row-major, `side * side`),
/// with `mix_of(tile)` giving a tile's grounds and weights (the renderer's `tile_mix`).
pub fn cell_classes(
    tiles: &[u8],
    side: usize,
    mix_of: impl Fn(u8) -> Vec<(String, f32)>,
) -> Vec<Option<GroundClass>> {
    let mut cache: BTreeMap<u8, Option<GroundClass>> = BTreeMap::new();
    tiles
        .iter()
        .take(side.saturating_mul(side))
        .map(|tile| {
            *cache
                .entry(*tile)
                .or_insert_with(|| cell_class(&mix_of(*tile)))
        })
        .collect()
}

/// The cells' classes from the map's own tile table (the live builder's `mixes`): each tile id's
/// [`crate::terrain_blend::tile_mix`] grounds, named through `name_of` (the ground rows' own
/// names, lowercased).
pub fn cell_classes_of(
    tiles: &[u8],
    side: usize,
    mixes: &[Vec<(crate::terrain_blend::Ground, f32)>],
    name_of: impl Fn(crate::terrain_blend::Ground) -> String,
) -> Vec<Option<GroundClass>> {
    use crate::terrain_blend::Ground;
    let mut cache: BTreeMap<u8, Option<GroundClass>> = BTreeMap::new();
    tiles
        .iter()
        .take(side.saturating_mul(side))
        .map(|tile| {
            *cache.entry(*tile).or_insert_with(|| {
                let mix = mixes.get(usize::from(*tile))?;
                // A flat stand-in is the map's border, not a ground: it counts for nothing.
                let named: Vec<(String, f32)> = mix
                    .iter()
                    .filter(|(g, _)| matches!(g, Ground::Landscape(_)))
                    .map(|(g, w)| (name_of(*g), *w))
                    .collect();
                cell_class(&named)
            })
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn cells(side: usize, lava: usize, snow: usize) -> Vec<Option<GroundClass>> {
        let mut out = vec![Some(GroundClass::Other); side * side];
        for slot in out.iter_mut().take(lava) {
            *slot = Some(GroundClass::Lava);
        }
        for slot in out.iter_mut().skip(lava).take(snow) {
            *slot = Some(GroundClass::Snow);
        }
        out
    }

    /// The names sort into the three classes, lava first.
    #[test]
    fn the_ground_names_sort_into_the_classes() {
        assert_eq!(
            GroundClass::of_name("landscape_island_052_lavarock"),
            GroundClass::Lava
        );
        assert_eq!(
            GroundClass::of_name("landscape_island_051_lavasand"),
            GroundClass::Lava
        );
        assert_eq!(
            GroundClass::of_name("landscape_island_019_snow"),
            GroundClass::Snow
        );
        assert_eq!(
            GroundClass::of_name("landscape_island_097_glacier"),
            GroundClass::Snow
        );
        assert_eq!(
            GroundClass::of_name("landscape_island_069_grass"),
            GroundClass::Other
        );
        assert_eq!(GroundClass::of_name("flat 0"), GroundClass::Other);
    }

    /// The shares decide the class at the thresholds: a little lava is not a lava map, much
    /// lava is, and where both pass the larger wins.
    #[test]
    fn the_shares_decide_the_class() {
        let side = 20;
        let plain = TileClimate::from_cells(&cells(side * side, 0, 0), side);
        assert_eq!(plain.class(), TileClass::Temperate);
        // 12 % lava: under the threshold, a temperate map with a lava field.
        let fringe = TileClimate::from_cells(&cells(side * side, 48, 0), side);
        assert!((fringe.lava - 0.12).abs() < 1e-4);
        assert_eq!(fringe.class(), TileClass::Temperate);
        // 18 % lava: the map is lava (The Rift's cells carry 0.176).
        let rift = TileClimate::from_cells(&cells(side * side, 72, 0), side);
        assert_eq!(rift.class(), TileClass::Lava);
        // 15 % snow: it only snows.
        let ice = TileClimate::from_cells(&cells(side * side, 0, 60), side);
        assert_eq!(ice.class(), TileClass::Snow);
        // Both above: the larger wins.
        let both = TileClimate::from_cells(&cells(side * side, 80, 100), side);
        assert_eq!(both.class(), TileClass::Snow);
        let both = TileClimate::from_cells(&cells(side * side, 100, 60), side);
        assert_eq!(both.class(), TileClass::Lava);
    }

    /// A cell takes the class of the ground that covers most of it; a cell without ground
    /// counts for nothing (the map's border and its water are not ground).
    #[test]
    fn a_cell_takes_its_largest_ground() {
        let mix = vec![
            ("landscape_island_069_grass".to_string(), 0.7),
            ("landscape_island_052_lavarock".to_string(), 0.3),
        ];
        assert_eq!(cell_class(&mix), Some(GroundClass::Other));
        let mix = vec![
            ("landscape_island_069_grass".to_string(), 0.2),
            ("landscape_island_052_lavarock".to_string(), 0.8),
        ];
        assert_eq!(cell_class(&mix), Some(GroundClass::Lava));
        assert_eq!(cell_class(&[]), None);
        let side = 4;
        let mut classes = cells(side * side, 0, 0);
        classes[0] = None;
        let climate = TileClimate::from_cells(&classes, side);
        assert!((climate.ground - 15.0 / 16.0).abs() < 1e-5);
    }

    /// The regions report where the lava sits: a lava corner reads hot, the rest cold.
    #[test]
    fn the_regions_show_where_the_lava_sits() {
        let side = 16;
        let mut classes = cells(side * side, 0, 0);
        // The top-left quarter is all lava.
        for y in 0..8 {
            for x in 0..8 {
                classes[y * side + x] = Some(GroundClass::Lava);
            }
        }
        let climate = TileClimate::from_cells(&classes, side);
        assert_eq!(climate.class(), TileClass::Lava);
        let regions = climate.regions(&classes, side);
        assert_eq!(regions.len(), REGIONS * REGIONS);
        // The first four blocks (the top-left quarter of the 8x8 report) are all lava.
        for (lava, _) in regions
            .iter()
            .take(2)
            .chain(regions.iter().skip(REGIONS).take(2))
        {
            assert!((lava - 1.0).abs() < 1e-5, "{lava}");
        }
        assert!(regions.get(5).is_some_and(|(lava, _)| *lava == 0.0));
        let note = climate.note(&regions);
        assert!(note.contains("Lava"), "{note}");
    }

    /// The cell classes come from the tile ids through the mix (one lookup per tile, cached).
    #[test]
    fn the_cell_classes_come_from_the_tiles() {
        // Tile 0: plain grass; tile 1: lava.
        let mix = |tile: u8| -> Vec<(String, f32)> {
            match tile {
                0 => vec![("grass".to_string(), 1.0)],
                1 => vec![("lavarock".to_string(), 1.0)],
                _ => Vec::new(),
            }
        };
        let tiles = [0u8, 1, 1, 0];
        let classes = cell_classes(&tiles, 2, mix);
        assert_eq!(
            classes,
            vec![
                Some(GroundClass::Other),
                Some(GroundClass::Lava),
                Some(GroundClass::Lava),
                Some(GroundClass::Other)
            ]
        );
    }
}
