// SPDX-License-Identifier: GPL-3.0-or-later
//! The tiling view (read-only this lane): each cell's tile type as a flat colour, plus a legend.
//!
//! # The colour rule (ours)
//!
//! The tile table (`docs/spec/MAP-01.md` MAP-01-05) carries no colour, and the engine's own
//! editor palette is not decoded. The colours here are **ours**: a fixed palette for the tile ids
//! a map uses, spread around the hue circle in the id's order so neighbouring ids look different,
//! with a fixed colour for the void (tile 0) and for water. The legend lists every id the map
//! uses, its cell count and its share, so a reviewer can read the picture.
//!
//! Painting tiles is the next lane (it needs the tile-mix semantics the knowledge base
//! documents); this view only shows what is there.

use std::collections::BTreeMap;

use sf_map::MapDocument;

/// The colour of tile id `key` (`0..=255`, or [`WATER_KEY`] for a flooded cell): a flat
/// `0..=1` RGBA.
///
/// The palette is the live view's own (`sf_render::live::tile_colour`, the golden-ratio hue step
/// that keeps neighbouring ids far apart), so the editor's tile view and the game's untextured
/// fallback cannot disagree on what a tile id looks like. The void (tile 0) is darkened, since
/// the live view draws it as the sea's floor rather than as a ground.
pub fn tile_colour(key: usize) -> [f32; 4] {
    let c = sf_render::live::tile_colour(key);
    if key == 0 && key != WATER_KEY {
        return [c[0] * 0.25, c[1] * 0.25, c[2] * 0.25, 1.0];
    }
    c
}

/// The key a flooded cell shades under (tile ids are `0..=255`).
pub const WATER_KEY: usize = 256;

/// One legend row: a tile id, how many cells carry it, and its share of the map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegendRow {
    pub tile: u8,
    pub cells: u64,
    pub share: f32,
}

/// The legend of a map's tile layer: every tile id in use, with its cell count, most used first
/// (ties by id). Water cells are reported under [`LegendRow::tile`]'s own id: the legend is about
/// the layer's bytes, and the water overlay is a separate colour.
pub fn legend(doc: &MapDocument) -> Vec<LegendRow> {
    let Some(layer) = doc.views.tile_layer.as_ref() else {
        return Vec::new();
    };
    let mut counts: BTreeMap<u8, u64> = BTreeMap::new();
    for &t in &layer.tiles {
        *counts.entry(t).or_insert(0) += 1;
    }
    let total: u64 = counts.values().sum();
    let mut rows: Vec<LegendRow> = counts
        .into_iter()
        .map(|(tile, cells)| LegendRow {
            tile,
            cells,
            share: if total > 0 {
                cells as f32 / total as f32
            } else {
                0.0
            },
        })
        .collect();
    rows.sort_by(|a, b| b.cells.cmp(&a.cells).then(a.tile.cmp(&b.tile)));
    rows
}

/// The legend's text: one line per row, the top `limit` ids by use (the panel draws the same
/// rows as a colour grid; this is the text form the status line and the tests read).
#[cfg_attr(not(test), allow(dead_code))]
pub fn legend_text(doc: &MapDocument, limit: usize) -> Vec<String> {
    legend(doc)
        .into_iter()
        .take(limit)
        .map(|r| {
            format!(
                "tile {:>3}  {:>9} cells  {:>5.1} %",
                r.tile,
                r.cells,
                r.share * 100.0
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn greyfell() -> Option<PathBuf> {
        let root = std::env::var_os("SPELLFORCE_CORPUS")?;
        let path = PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        path.is_file().then_some(path)
    }

    #[test]
    fn the_palette_separates_the_void_water_and_tiles() {
        assert_ne!(tile_colour(0), tile_colour(1));
        assert_ne!(tile_colour(WATER_KEY), tile_colour(0));
        assert_ne!(tile_colour(1), tile_colour(2));
        for key in 0..=255 {
            let c = tile_colour(key);
            assert!(c.iter().all(|v| (0.0..=1.0).contains(v)), "tile {key}");
        }
    }

    #[test]
    fn the_legend_counts_every_cell_of_a_corpus_map() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let doc = sf_map::MapDocument::load(&path).expect("Greyfell parses");
        let rows = legend(&doc);
        assert!(!rows.is_empty());
        let side = doc
            .views
            .tile_layer
            .as_ref()
            .map(|l| l.map_size)
            .unwrap_or(0);
        let total: u64 = rows.iter().map(|r| r.cells).sum();
        assert_eq!(total, u64::from(side) * u64::from(side));
        let share: f32 = rows.iter().map(|r| r.share).sum();
        assert!((share - 1.0).abs() < 1e-3, "shares sum to {share}");
        // Most used first.
        assert!(rows.windows(2).all(|w| w[0].cells >= w[1].cells));
        assert!(!legend_text(&doc, 5).is_empty());
    }
}
