// SPDX-License-Identifier: GPL-3.0-or-later
//! Human-readable names for a map's tile ids and for the grounds it paints with
//! (`docs/spec/MAP-01.md`, MAP-01-11).
//!
//! The map stores tile ids, not words. The game itself names a ground only by its texture block:
//! the tile table's byte 0 is a *texture slot* (chunk 3, MAP-01-05), chunk `0x4` maps a slot to a
//! **material row** of `mesh/landscape_island_textures.msb`, and that row's material carries the
//! ground's base texture (`texture/terrain/landscape_island_<row>_<kind>_l<level>.tga`,
//! `texture/landscape_island_<row>_<kind>.dds`). The `<kind>` word is the only name the shipped
//! data gives a ground — `grass`, `stone`, `desert`, `snow`, `glacier`, `loam`, `lake`, `flowers`,
//! `hay`, `mud`, `rock`, `grassrock`, `lavarock`, `lavapath`, `stonegrass`, `bluestone`,
//! `redstone`, `path`, `base` — and that is what this module turns into a label:
//!
//! * **A ground** is named after its kind, capitalised: `landscape_island_002_grass` is *Grass*.
//!   A kind the map paints with more than once is numbered by the ground's own material row among
//!   that kind in this map (*Grass 1*, *Grass 2*), so two rows never show the same label; the raw
//!   row, the texture file and the tile ids stay in the hover text ([`TileNames::ground_tooltip`]).
//! * **A tile id** is named after its mix (`sf_render::terrain_blend::tile_mix`, MAP-01-T2: slot A
//!   byte 0, slot B byte 1 with byte 4 as its weight, slot C byte 2 with byte 5): one ground gives
//!   its name, two or three give *Flowers + Loam*, tile 0 is *Void* and an id with no texture is
//!   *No ground*.
//! * **A texture slot that names no ground** (nothing in chunk `0x4`, a row the mesh does not
//!   have) falls back to `Ground type <row>`, and a map with no tile table at all names every id
//!   `Ground type <id>` — the only case where a bare number stands as the label.
//!
//! The picker in the textured view offers the **paintable grounds**: every base ground
//! (`sf_render::terrain_blend::Ground::Landscape`, never the `...D` edge pictures) the map's own
//! tile table can paint, with the lowest tile id whose mix is fully that ground. Painting that id
//! is how the game itself paints a ground.
//!
//! `[decomp]` 0x006C32D0 (slot to material row), 0x0089F4E0 (tile mix), 0x008A13C0 (row texture);
//! the names themselves come from the install's files, never from a table of ours.

use std::collections::BTreeMap;

use sf_map::MapDocument;
use sf_render::art::Art;
use sf_render::terrain_blend::{tile_mix, Ground};

use super::passability::TileTable;

/// Tile ids a ground can be painted through: the base ids (the engine's edge variants start at
/// 224, MAP-01-05).
const LAST_BASE_TILE: u8 = 223;
/// Chunk 4's table length: 32 base slots and 31 `...D` slots (MAP-01-T2).
const SLOT_TABLE_LEN: usize = 63;

/// A ground the picker can paint, with the tile id that paints it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pickable {
    /// The ground (a landscape material row).
    pub ground: Ground,
    /// The lowest tile id whose mix is this ground alone (or its largest share).
    pub tile: u8,
}

impl Pickable {
    /// The landscape material row this ground is.
    pub fn row(self) -> u8 {
        match self.ground {
            Ground::Landscape(n) => n,
            Ground::LandscapeD(n) => n,
            Ground::Flat(_) | Ground::Water => 0,
        }
    }
}

/// The names of one map's tile ids and grounds.
#[derive(Clone, Debug, Default)]
pub struct TileNames {
    /// The map's tile table (chunk 3), if it carries one.
    table: Option<TileTable>,
    /// Chunk 4's slot to material row table, as stored.
    slots: Vec<u8>,
    /// Per tile id: its mix. Empty for an id with no usable table entry.
    mixes: Vec<Vec<(Ground, f32)>>,
    /// Ground (landscape material row) -> its label.
    ground_names: BTreeMap<u8, String>,
    /// Ground (landscape material row) -> the install's texture file for it.
    ground_files: BTreeMap<u8, String>,
    /// Per tile id: its label.
    names: Vec<String>,
    /// The grounds the picker offers, in material-row order.
    pickable: Vec<Pickable>,
}

impl TileNames {
    /// Build the names for a map. `art` supplies the shipped texture-block names; without it the
    /// labels come from the texture files the install lists, else from the material row.
    pub fn build(doc: &MapDocument, art: Option<&Art>) -> Self {
        let table = TileTable::from_document(doc);
        let slots: Vec<u8> = doc
            .chunks_with(4)
            .into_iter()
            .next()
            .map(|c| c.payload.iter().take(SLOT_TABLE_LEN).copied().collect())
            .unwrap_or_default();
        let mut mixes = vec![Vec::new(); 256];
        let mut names = vec![String::new(); 256];
        let Some(table) = table else {
            for (tile, slot) in names.iter_mut().enumerate() {
                *slot = if tile == 0 {
                    "Void".to_string()
                } else {
                    format!("Ground type {tile}")
                };
            }
            return Self {
                table: None,
                slots,
                mixes,
                ground_names: BTreeMap::new(),
                ground_files: BTreeMap::new(),
                names,
                pickable: Vec::new(),
            };
        };
        let mut kinds = ground_kinds(art);
        // The grounds this table can paint, so a repeated kind can be numbered within the map.
        let mut used: Vec<u8> = Vec::new();
        for tile in 0..=254u8 {
            if !table.is_defined(tile) {
                continue;
            }
            let mix = tile_mix(tile, &table.entry(tile), &slots);
            for (ground, _) in &mix {
                if let Some(row) = ground_row(*ground) {
                    if !used.contains(&row) {
                        used.push(row);
                    }
                }
            }
            if let Some(slot) = mixes.get_mut(usize::from(tile)) {
                *slot = mix;
            }
        }
        used.sort_unstable();
        let mut ground_names = BTreeMap::new();
        let mut ground_files = BTreeMap::new();
        for row in &used {
            let entry = kinds.remove(row);
            ground_names.insert(
                *row,
                entry
                    .as_ref()
                    .map(|e| e.0.clone())
                    .unwrap_or_else(|| fallback_kind(*row)),
            );
            ground_files.insert(
                *row,
                entry
                    .map(|e| e.1)
                    .unwrap_or_else(|| format!("landscape_island_{row:03}_<unknown>")),
            );
        }
        // Number a kind the map uses more than once, by material row among that kind.
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for name in ground_names.values() {
            *counts.entry(name.clone()).or_default() += 1;
        }
        let mut running: BTreeMap<String, usize> = BTreeMap::new();
        for (row, name) in ground_names.clone() {
            if counts.get(&name).copied().unwrap_or(0) > 1 {
                let n = running.entry(name.clone()).or_insert(0);
                *n += 1;
                if let Some(slot) = ground_names.get_mut(&row) {
                    *slot = format!("{name} {n}");
                }
            }
        }
        for tile in 1..=254u8 {
            let name = if !table.is_defined(tile) {
                "No ground".to_string()
            } else {
                let mix = mixes
                    .get(usize::from(tile))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                mix_name(mix, &ground_names)
            };
            if let Some(slot) = names.get_mut(usize::from(tile)) {
                *slot = name;
            }
        }
        if let Some(slot) = names.first_mut() {
            *slot = "Void".to_string();
        }
        let pickable = pickable_grounds(&mixes, LAST_BASE_TILE);
        Self {
            table: Some(table),
            slots,
            mixes,
            ground_names,
            ground_files,
            names,
            pickable,
        }
    }

    /// The label of a tile id.
    pub fn tile_name(&self, tile: u8) -> String {
        self.names
            .get(usize::from(tile))
            .filter(|n| !n.is_empty())
            .cloned()
            .unwrap_or_else(|| "No ground".to_string())
    }

    /// The label of a ground (a `...D` variant shows its base ground's label).
    pub fn ground_name(&self, ground: Ground) -> String {
        match ground_row(ground) {
            Some(row) => self
                .ground_names
                .get(&row)
                .cloned()
                .unwrap_or_else(|| fallback_kind(row)),
            None => match ground {
                Ground::Flat(_) => "No ground".to_string(),
                Ground::Water => "Water".to_string(),
                Ground::Landscape(_) | Ground::LandscapeD(_) => "Ground".to_string(),
            },
        }
    }

    /// The tile ids' mix, empty for an id without a ground.
    pub fn mix_of(&self, tile: u8) -> &[(Ground, f32)] {
        self.mixes
            .get(usize::from(tile))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// The install's texture name of a ground (the material's base map, without an extension),
    /// `None` when nothing named it.
    pub fn ground_file(&self, row: u8) -> Option<&str> {
        self.ground_files.get(&row).map(String::as_str)
    }

    /// The label of a ground by its material row.
    pub fn ground_label(&self, row: u8) -> String {
        self.ground_names
            .get(&row)
            .cloned()
            .unwrap_or_else(|| fallback_kind(row))
    }

    /// The grounds the textured view's picker offers, in material-row order.
    pub fn pickable(&self) -> &[Pickable] {
        &self.pickable
    }

    /// The hover text of a tile id: its raw fields, its slots and the grounds' rows and files.
    pub fn tile_tooltip(&self, tile: u8) -> String {
        let mix = self.mix_of(tile);
        let grounds = if mix.is_empty() {
            "no ground".to_string()
        } else {
            mix.iter()
                .map(|(g, w)| format!("{} ({:.0} %)", self.ground_name(*g), f64::from(*w) * 100.0))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let entry = self
            .table
            .as_ref()
            .map(|t| t.entry(tile))
            .unwrap_or([0u8; 14]);
        format!(
            "Tile {tile} · {grounds} · table slots {}/{}/{} (weights {}/{}) · base {} · edge {}",
            entry[0], entry[1], entry[2], entry[4], entry[5], entry[7], entry[6]
        )
    }

    /// The hover text of a pickable ground: its material row, the texture file and the tile ids.
    pub fn ground_tooltip(&self, pick: &Pickable) -> String {
        let row = ground_row(pick.ground).unwrap_or(0);
        let slot = self
            .slots
            .iter()
            .position(|n| *n == row && *n != 0)
            .unwrap_or(0);
        let ok = self
            .mixes
            .iter()
            .enumerate()
            .filter(|(_, mix)| mix.len() == 1 && mix.first().map(|m| m.0) == Some(pick.ground))
            .filter_map(|(id, _)| u8::try_from(id).ok())
            .collect::<Vec<_>>();
        let ids = if ok.is_empty() {
            format!("{}", pick.tile)
        } else {
            ok.iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let file = self
            .ground_files
            .get(&row)
            .cloned()
            .unwrap_or_else(|| format!("landscape_island_{row:03}_<unknown>"));
        format!(
            "Landscape material row {row} · slot {slot} · texture {file} · tile id{} {ids}",
            crate::ui::widgets::plural_suffix(ok.len().max(1))
        )
    }

    /// The paint tick: `painted` is the tile the map currently shows at a cell. `None` for a tile
    /// with no ground, so a legend can skip it.
    pub fn legend_name(&self, tile: u8) -> Option<String> {
        self.table
            .as_ref()
            .is_some_and(|t| t.is_defined(tile))
            .then(|| self.tile_name(tile))
    }
}

/// The material row a ground stands for: a `...D` variant is its base row (the same ground's
/// edge picture, MAP-01-T2).
fn ground_row(ground: Ground) -> Option<u8> {
    match ground {
        Ground::Landscape(n) => Some(n),
        Ground::LandscapeD(n) => Some(n),
        Ground::Flat(_) | Ground::Water => None,
    }
}

/// The fallback label of a material row: `Ground type <row>`.
fn fallback_kind(row: u8) -> String {
    format!("Ground type {row}")
}

/// A tile's label from its mix.
fn mix_name(mix: &[(Ground, f32)], names: &BTreeMap<u8, String>) -> String {
    if mix.is_empty() {
        return "No ground".to_string();
    }
    if mix.len() == 1 {
        if let Some((ground, _)) = mix.first() {
            return match ground {
                Ground::Flat(_) => "No ground".to_string(),
                Ground::Water => "Water".to_string(),
                _ => ground_row(*ground)
                    .and_then(|row| names.get(&row).cloned())
                    .or_else(|| ground_row(*ground).map(fallback_kind))
                    .unwrap_or_else(|| "No ground".to_string()),
            };
        }
    }
    let mut parts: Vec<String> = Vec::new();
    for (ground, weight) in mix {
        if *weight <= 0.0 {
            continue;
        }
        let name = match ground {
            Ground::Flat(_) => "No ground".to_string(),
            Ground::Water => "Water".to_string(),
            _ => ground_row(*ground)
                .and_then(|row| names.get(&row).cloned())
                .or_else(|| ground_row(*ground).map(fallback_kind))
                .unwrap_or_else(|| "No ground".to_string()),
        };
        if !parts.contains(&name) {
            parts.push(name);
        }
    }
    if parts.is_empty() {
        "No ground".to_string()
    } else {
        parts.join(" + ")
    }
}

/// Every base ground the table can paint, with its representative tile id.
fn pickable_grounds(mixes: &[Vec<(Ground, f32)>], last: u8) -> Vec<Pickable> {
    let mut best: BTreeMap<u8, (u8, f32)> = BTreeMap::new();
    for (id, mix) in mixes.iter().enumerate() {
        let Ok(tile) = u8::try_from(id) else {
            continue;
        };
        if tile == 0 || tile > last {
            continue;
        }
        for (ground, weight) in mix {
            let Ground::Landscape(row) = ground else {
                continue;
            };
            // Later tiles never replace an earlier one at the same weight: the lowest id wins.
            let score = if mix.len() == 1 { 2.0 } else { *weight };
            match best.get(row) {
                Some((_, had)) if *had >= score => {}
                _ => {
                    best.insert(*row, (tile, score));
                }
            }
        }
    }
    best.into_iter()
        .map(|(row, (tile, _))| Pickable {
            ground: Ground::Landscape(row),
            tile,
        })
        .collect()
}

/// The kind word of every material row the install's mesh names (`grass`, `stone`, ...), read
/// from `mesh/landscape_island_textures.msb`; the texture files fill the rows it does not carry.
/// The pair is `(kind, the texture file's stem)`.
fn ground_kinds(art: Option<&Art>) -> BTreeMap<u8, (String, String)> {
    let mut kinds: BTreeMap<u8, (String, String)> = BTreeMap::new();
    let names: Vec<Option<String>> = match art {
        Some(art) => art
            .read("mesh/landscape_island_textures.msb")
            .and_then(|bytes| sf_assets::MsbDocument::parse(&bytes).ok())
            .map(|doc| {
                doc.submeshes
                    .iter()
                    .map(|block| block.material_texture_name())
                    .collect()
            })
            .unwrap_or_default(),
        None => Vec::new(),
    };
    for (row, name) in names.iter().enumerate() {
        let Ok(row) = u8::try_from(row) else {
            break;
        };
        if row == 0 {
            continue;
        }
        if let Some(name) = name {
            if let Some(kind) = kind_of_texture_name(name) {
                kinds.insert(row, (kind, name.clone()));
            }
        }
    }
    if let Some(art) = art {
        // Rows the mesh does not name: the install's own landscape texture list, by number.
        for row in 1..=119u8 {
            if kinds.contains_key(&row) {
                continue;
            }
            if let Some(path) = art.landscape_texture(u16::from(row)) {
                if let Some(kind) = kind_of_texture_name(path) {
                    kinds.insert(row, (kind, path.to_string()));
                }
            }
        }
    }
    kinds
}

/// `texture/terrain/landscape_island_002_grass_l1.tga` -> `Grass`; `texture/landscape_island_002_
/// grass.dds` -> `Grass`; a name that is not a landscape texture gives `None`. A `...D` block
/// (`landscape_island_002_grassD`) reads as its base ground's kind; a lowercase `d` is part of the
/// word (`mud`, `sand`).
pub fn kind_of_texture_name(name: &str) -> Option<String> {
    let prefix = "landscape_island_";
    let lower = name.to_ascii_lowercase();
    let at = lower.find(prefix)? + prefix.len();
    let rest = name.get(at..)?;
    let rest = rest.get(3..)?.strip_prefix('_')?;
    let mut stem = rest;
    if let Some(dot) = stem.find('.') {
        stem = stem.get(..dot)?;
    }
    // The level suffix (`_l1`..`_l12`) and the file extension are not part of the kind.
    if let Some(level) = stem.rfind("_l") {
        let tail = stem.get(level + 2..)?;
        if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
            stem = stem.get(..level)?;
        }
    }
    let stem = stem
        .strip_suffix('D')
        .filter(|s| !s.is_empty())
        .unwrap_or(stem);
    let stem = stem.to_ascii_lowercase();
    let words: Vec<String> = stem
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .filter(|w| !w.is_empty())
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The groups the ground palette sorts its grounds into (r70). The game names no category for a
/// ground; the kind word of its texture block (`Grass`, `Lavarock`, ...) is the only text there
/// is, so the group is read from that word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GroundCategory {
    /// Grass, meadow, moss, forest floor, fields.
    Green,
    /// Earth, mud, dirt, clay, swamp.
    Earth,
    /// Rock, stone, cliffs, gravel.
    Rock,
    /// Sand, desert, dunes.
    Sand,
    /// Snow and ice.
    Snow,
    /// Lava, ash, fire, burnt ground.
    Fire,
    /// Roads, paving, floors, ruins.
    Built,
    /// Anything else.
    Other,
}

impl GroundCategory {
    /// Every group, in palette order.
    pub const ALL: [GroundCategory; 8] = [
        GroundCategory::Green,
        GroundCategory::Earth,
        GroundCategory::Rock,
        GroundCategory::Sand,
        GroundCategory::Snow,
        GroundCategory::Fire,
        GroundCategory::Built,
        GroundCategory::Other,
    ];

    /// The heading the palette shows.
    pub fn label(self) -> &'static str {
        match self {
            GroundCategory::Green => "Grass and plants",
            GroundCategory::Earth => "Earth and mud",
            GroundCategory::Rock => "Rock and stone",
            GroundCategory::Sand => "Sand and desert",
            GroundCategory::Snow => "Snow and ice",
            GroundCategory::Fire => "Lava and ash",
            GroundCategory::Built => "Roads and floors",
            GroundCategory::Other => "Other",
        }
    }
}

/// The group a ground label belongs to, by the words in it.
pub fn ground_category(label: &str) -> GroundCategory {
    let l = label.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| l.contains(w));
    if has(&["lava", "ash", "fire", "burnt", "magma", "volcan"]) {
        GroundCategory::Fire
    } else if has(&["snow", "ice", "frost", "glacier"]) {
        GroundCategory::Snow
    } else if has(&["sand", "desert", "dune"]) {
        GroundCategory::Sand
    } else if has(&[
        "road", "path", "floor", "paving", "brick", "tile", "ruin", "cobble",
    ]) {
        GroundCategory::Built
    } else if has(&["rock", "stone", "cliff", "gravel", "slate", "granite"]) {
        GroundCategory::Rock
    } else if has(&[
        "mud", "dirt", "earth", "soil", "clay", "swamp", "bog", "mire",
    ]) {
        GroundCategory::Earth
    } else if has(&[
        "grass", "meadow", "moss", "forest", "field", "leaf", "plant", "flower",
    ]) {
        GroundCategory::Green
    } else {
        GroundCategory::Other
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grounds_sort_into_groups_by_their_kind_word() {
        assert_eq!(ground_category("Grass 2"), GroundCategory::Green);
        assert_eq!(ground_category("Lavarock"), GroundCategory::Fire);
        assert_eq!(ground_category("Sand"), GroundCategory::Sand);
        assert_eq!(ground_category("Mud"), GroundCategory::Earth);
        assert_eq!(ground_category("Snow"), GroundCategory::Snow);
        assert_eq!(ground_category("Cliff rock"), GroundCategory::Rock);
        assert_eq!(ground_category("Zzz"), GroundCategory::Other);
    }

    #[test]
    fn a_texture_name_names_its_kind() {
        assert_eq!(
            kind_of_texture_name("texture/terrain/landscape_island_002_grass_l1.tga").as_deref(),
            Some("Grass")
        );
        assert_eq!(
            kind_of_texture_name("texture/landscape_island_034_lavarock.dds").as_deref(),
            Some("Lavarock")
        );
        assert_eq!(
            kind_of_texture_name("texture/landscape_island_002_grassd.dds").as_deref(),
            Some("Grassd")
        );
        assert_eq!(
            kind_of_texture_name("texture/landscape_island_002_grassD").as_deref(),
            Some("Grass")
        );
        assert_eq!(
            kind_of_texture_name("texture/terrain/landscape_island_027_mud_l1.tga").as_deref(),
            Some("Mud")
        );
        assert_eq!(
            kind_of_texture_name("texture/landscape_island_060_sand.dds").as_deref(),
            Some("Sand")
        );
        assert_eq!(
            kind_of_texture_name("texture/landscape_island_097_glacier_l12.tga").as_deref(),
            Some("Glacier")
        );
        assert_eq!(kind_of_texture_name("texture/grass.dds"), None);
        assert_eq!(kind_of_texture_name("landscape_island_"), None);
    }

    #[test]
    fn the_fallback_names_a_row_nothing_names() {
        assert_eq!(fallback_kind(37), "Ground type 37");
        let names = TileNames::default();
        assert!(names.legend_name(3).is_none());
        assert_eq!(names.tile_name(3), "No ground");
        assert!(names.pickable().is_empty());
    }

    #[test]
    fn a_mix_of_two_grounds_reads_as_both_names() {
        let mut names = BTreeMap::new();
        names.insert(1, "Grass 1".to_string());
        names.insert(2, "Stone 1".to_string());
        let mix = vec![(Ground::Landscape(1), 0.4), (Ground::Landscape(2), 0.6)];
        assert_eq!(mix_name(&mix, &names), "Grass 1 + Stone 1");
        assert_eq!(mix_name(&[(Ground::Water, 1.0)], &names), "Water");
        assert_eq!(mix_name(&[], &names), "No ground");
    }

    #[test]
    fn the_pickable_grounds_are_base_grounds_with_their_lowest_tile() {
        let mut mixes = vec![Vec::new(); 256];
        mixes[1] = vec![(Ground::Landscape(2), 1.0)];
        mixes[7] = vec![(Ground::Landscape(2), 1.0)];
        mixes[32] = vec![(Ground::Landscape(2), 0.5), (Ground::Landscape(3), 0.5)];
        mixes[224] = vec![(Ground::LandscapeD(2), 1.0)];
        let picks = pickable_grounds(&mixes, LAST_BASE_TILE);
        let grass = picks
            .iter()
            .find(|p| p.ground == Ground::Landscape(2))
            .expect("the grass ground is pickable");
        assert_eq!(grass.tile, 1, "the lowest tile that paints it alone");
        let loam = picks
            .iter()
            .find(|p| p.ground == Ground::Landscape(3))
            .expect("the mixed ground is pickable");
        assert_eq!(loam.tile, 32);
        assert!(picks.iter().all(|p| p.ground != Ground::LandscapeD(2)));
    }

    /// A corpus map's names: every paintable ground carries a word from the shipped texture
    /// blocks, no two read the same, and the tile ids follow the map's own table.
    #[test]
    fn a_corpus_maps_grounds_are_named_from_the_install_and_never_repeat() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let path = std::path::PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        if !path.is_file() {
            eprintln!("skipped: Greyfell absent");
            return;
        }
        let Ok(doc) = sf_map::MapDocument::load(&path) else {
            eprintln!("skipped: Greyfell does not parse");
            return;
        };
        let names = TileNames::build(&doc, None);
        assert_eq!(names.tile_name(0), "Void");
        let picks = names.pickable();
        assert!(!picks.is_empty(), "Greyfell's table names grounds");
        let labels: Vec<String> = picks.iter().map(|p| names.ground_label(p.row())).collect();
        let mut unique = labels.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), labels.len(), "the labels repeat: {labels:?}");
        assert!(
            names.pickable()[0].tile < 224,
            "the picker paints base tile ids"
        );
        for pick in picks {
            assert!(names
                .tile_tooltip(pick.tile)
                .contains(&format!("Tile {}", pick.tile)));
            assert!(names
                .ground_tooltip(pick)
                .contains(&format!("row {}", pick.row())));
        }
        // With the install's art open the labels are the texture blocks' own kinds.
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            eprintln!("skipped: SPELLFORCE_INSTALL absent, labels stay the fallback");
            return;
        };
        let install = std::path::PathBuf::from(install);
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            eprintln!("skipped: no GameData.cff");
            return;
        };
        let Ok(art) = sf_render::Art::open(&install, &db) else {
            eprintln!("skipped: the install's art does not open");
            return;
        };
        let named = TileNames::build(&doc, Some(&art));
        let labels: Vec<String> = named
            .pickable()
            .iter()
            .map(|p| named.ground_label(p.row()))
            .collect();
        assert!(
            labels
                .iter()
                .any(|l| ["Grass", "Stone", "Desert", "Path", "Snow", "Glacier"]
                    .iter()
                    .any(|kind| l.starts_with(kind))),
            "the shipped kinds name the grounds: {labels:?}"
        );
        assert!(
            !labels.iter().any(|l| l.starts_with("Ground type")),
            "every ground has a name: {labels:?}"
        );
        let mut unique = labels.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), labels.len(), "the labels repeat: {labels:?}");
        for pick in named.pickable() {
            let file = named
                .ground_file(pick.row())
                .expect("a named ground has its texture file");
            assert!(
                file.contains("landscape_island_"),
                "the file is the install's own: {file}"
            );
        }
    }
}
