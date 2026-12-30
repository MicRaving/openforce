// SPDX-License-Identifier: GPL-3.0-or-later
//! Template content (UX-22, EDT-08): a new project from a template holds something to edit.
//!
//! Before this module a template only chose the section the editor opened; two projects made
//! from any template were the same empty skeleton. Now the New-project dialog's Create writes a
//! starter kit into the folder:
//!
//! | template | content |
//! |---|---|
//! | Blank mod | nothing: the owner's "An empty project" promise stays true |
//! | Custom campaign map | a sample map with one placed unit and a start point |
//! | Quest with dialog | the sample map and a quest with one "reach a place" objective |
//! | New faction | the sample map and a copied race (the Factions wizard's own copy) |
//! | Re-balance units and items | the sample map and a copied unit with a stronger armour value |
//! | Spell with a new effect | the sample map and a first spell row's mana raised |
//!
//! # The sample map
//!
//! The map is generated, not copied: 64 × 64 cells of the shipped test map's blank ground tile
//! (`map/campaign/test.map` is 248,003 of 262,144 cells on tile 6), a flat height field, the
//! same four-byte settings payload, one start point in the middle and one unit standing there.
//! It reads back through [`sf_map::MapDocument`] and the terrain editor, and it gives the hub's
//! live check a real map to lint.
//!
//! # Data content
//!
//! The data files are the same `data/<chunk>.json` overlays the editors write
//! ([`crate::dbedit::overlay`]), made from a [`TableDoc`] loaded over the game folder. A machine
//! with no game folder gets the sample map and a note; the folder's files are never invented.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::json;
use sf_map::{MapChunk, MapDocument, MapHeader};

use crate::dbedit::model::TableDoc;
use crate::ui::start::{NewProjectRequest, Template};

/// The cell the sample map's unit and start point stand on, for a `SAMPLE_SIDE` map.
pub const SAMPLE_SIDE: u16 = 64;
/// The shipped blank map's ground tile (`map/campaign/test.map`).
pub const SAMPLE_TILE: u8 = 6;
/// The unit the sample map places: the first row of the shipped unit table (2024). The table's
/// ids start at 21; an id it does not hold is dropped by the game's loader, so the sample's unit
/// would never appear.
pub const SAMPLE_UNIT: u16 = 21;

/// What a seed wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seeded {
    /// Content files the project file should list, relative to its folder: `(path, kind)`.
    pub content: Vec<(String, String)>,
    /// The sample map, when one was written (the caller makes it the Play target).
    pub map: Option<PathBuf>,
    /// Every file the seed wrote.
    pub files: Vec<PathBuf>,
    /// What could not be seeded and why (a missing game folder, a database that would not load).
    pub notes: Vec<String>,
}

/// Seed the template's content into the project's folder. Never fails: a step that cannot run is
/// a note, so the project is still created.
pub fn seed(request: &NewProjectRequest, install: Option<&Path>) -> Seeded {
    let mut seeded = Seeded::default();
    if request.template == Template::Blank {
        return seeded;
    }
    let folder = &request.folder;
    let map_name = format!("{}_sample.map", request.project.mod_id);
    let map_path = folder.join("maps").join(&map_name);
    match write_sample_map(&map_path) {
        Ok(()) => {
            seeded
                .content
                .push((format!("maps/{map_name}"), "map".to_string()));
            seeded.files.push(map_path.clone());
            seeded.map = Some(map_path.clone());
        }
        Err(e) => seeded.notes.push(format!("the sample map: {e}")),
    }
    let Some(install) = install else {
        seeded
            .notes
            .push("no game folder is known: the template's data content was not made".to_string());
        return seeded;
    };
    let extra = match request.template {
        Template::Quest => seed_quest(folder, &request.project.display_name, &map_path, install),
        Template::Faction => seed_faction(folder, install),
        Template::Spell => seed_spell(folder, install),
        Template::Rebalance => seed_unit(folder, install),
        Template::Blank | Template::CampaignMap => Ok(Vec::new()),
    };
    match extra {
        Ok(files) => seeded.files.extend(files),
        Err(e) => seeded.notes.push(e),
    }
    seeded
}

/// Write the generated sample map at `path`.
pub fn write_sample_map(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, sample_map(SAMPLE_SIDE, 1)).map_err(|e| format!("{}: {e}", path.display()))
}

/// A generated map: `side` × `side` cells of the blank ground tile on a flat height field, the
/// map settings, one start point in the middle and `units` unit records standing on that cell.
///
/// `units` is clamped to 64; `side` to 8..=1024. The bytes are a ChunkFile v3 container, as the
/// game and the editor read it.
pub fn sample_map(side: u16, units: usize) -> Vec<u8> {
    generated_map(side, SAMPLE_TILE, 0, 1, units)
}

/// A generated empty map: `side` × `side` cells of ground `tile` on a flat height field of
/// `height`, the climate `climate` (a shipped weather type, `terrain::climate::TYPES`), the
/// ground tables, one start point in the middle and no placed units. The New map dialog writes
/// its file: the game and the editor load it like any map.
pub fn empty_map(side: u16, tile: u8, height: u16, climate: u8) -> Vec<u8> {
    // Tile 0 is the void: a map of it has no ground at all.
    generated_map(side, tile.max(1), height, climate.min(7), 0)
}

fn generated_map(side: u16, tile: u8, height: u16, climate: u8, units: usize) -> Vec<u8> {
    let side = side.clamp(8, 1024);
    let cells = usize::from(side) * usize::from(side);
    let mut chunks = Vec::new();
    // The tile layer: map size, its flags byte (0 in the test map), then one byte per cell.
    let mut tiles = Vec::with_capacity(cells + 3);
    tiles.extend_from_slice(&side.to_le_bytes());
    tiles.push(0);
    tiles.extend(std::iter::repeat_n(tile, cells));
    chunks.push(MapChunk {
        id: u32::from(sf_map::CHUNK_TILE_LAYER),
        slot: 0,
        base_id: sf_map::CHUNK_TILE_LAYER,
        version: 6,
        flags: 0,
        payload: tiles,
    });
    // One height row per row of the map, all at `height`.
    let height_bytes = height.to_le_bytes();
    for row in 0..side {
        let mut payload = Vec::with_capacity(usize::from(side) * 2);
        for _ in 0..side {
            payload.extend_from_slice(&height_bytes);
        }
        chunks.push(MapChunk {
            id: (u32::from(row) << 16) | u32::from(sf_map::CHUNK_SLOT),
            slot: row,
            base_id: sf_map::CHUNK_SLOT,
            version: 6,
            flags: 0,
            payload,
        });
    }
    // The ground tile table (chunk 3): 255 entries of 14 bytes, each entry mapping its own tile
    // id to itself (bytes 6 and 7, the edge and base tile; `docs/spec/MAP-01.md` MAP-01-05, read
    // by `terrain::passability::TileTable`). Without a table passability cannot be computed and
    // the map's lint reports an error; an all-zero table would rewrite every cell to tile 0 (the
    // void).
    let mut table = vec![0u8; 255 * 14];
    for tile in 0..255usize {
        if let Some(entry) = table.get_mut(tile * 14..(tile + 1) * 14) {
            if let Some(byte) = entry.get_mut(6) {
                *byte = tile as u8; // edge
            }
            if let Some(byte) = entry.get_mut(7) {
                *byte = tile as u8; // base
            }
            // The ground's texture (MAP-01-T2): byte 0 is the texture slot, byte 3 its weight.
            // As in the shipped `map/campaign/test.map`, tile n in 1..=31 draws slot n.
            if (1..32).contains(&tile) {
                if let Some(slot) = entry.get_mut(0) {
                    *slot = tile as u8;
                }
                if let Some(weight) = entry.get_mut(3) {
                    *weight = 255;
                }
            }
        }
    }
    chunks.push(MapChunk {
        id: u32::from(sf_map::CHUNK_GROUND),
        slot: 0,
        base_id: sf_map::CHUNK_GROUND,
        version: 3,
        flags: 0,
        payload: table,
    });
    // The slot table (chunk 4, MAP-01-T2): which material row each of the 63 texture slots
    // names. `test.map`'s: slots 0..=31 are rows 0..=31, slots 32..=62 the rows 120..=150.
    // Without it every slot names no ground and the map draws flat.
    chunks.push(MapChunk {
        id: u32::from(sf_map::CHUNK_MAP_INFO),
        slot: 0,
        base_id: sf_map::CHUNK_MAP_INFO,
        version: 4,
        flags: 0,
        payload: (0u8..32).chain(120u8..=150).collect(),
    });
    // The settings payload the shipped test map carries (four bytes: format, weather type,
    // time of day), with the climate the caller chose.
    chunks.push(MapChunk {
        id: u32::from(sf_map::CHUNK_SETTINGS),
        slot: 0,
        base_id: sf_map::CHUNK_SETTINGS,
        version: 3,
        flags: 0,
        payload: vec![1, climate, 100, 0],
    });
    // A start point in the middle: `u32` count, then x, y and the name's text id (0: none).
    let centre = side / 2;
    let mut points = Vec::with_capacity(12);
    points.extend_from_slice(&1u32.to_le_bytes());
    points.extend_from_slice(&centre.to_le_bytes());
    points.extend_from_slice(&centre.to_le_bytes());
    points.extend_from_slice(&0u32.to_le_bytes());
    chunks.push(MapChunk {
        id: u32::from(sf_map::CHUNK_START_POINTS),
        slot: 0,
        base_id: sf_map::CHUNK_START_POINTS,
        version: 1,
        flags: 0,
        payload: points,
    });
    // The units: bare 14-byte v5 records (chunk 0xC, cell, unit id, the unestablished words,
    // the owner clan; no count word). The unit is [`SAMPLE_UNIT`], the unit table's first row.
    let units = units.min(64);
    if units > 0 {
        let mut records = Vec::with_capacity(units * 14);
        for i in 0..units {
            let cell = centre.saturating_add(u16::try_from(i % 8).unwrap_or(0));
            records.extend_from_slice(&cell.to_le_bytes()); // x
            records.extend_from_slice(&cell.to_le_bytes()); // y
            records.extend_from_slice(&0u16.to_le_bytes()); // +4
            records.extend_from_slice(&SAMPLE_UNIT.to_le_bytes()); // UnitID
            records.extend_from_slice(&0u16.to_le_bytes()); // +8
            records.extend_from_slice(&0u16.to_le_bytes()); // +10
            records.push(0); // owner clan: none
            records.push(0); // +13
        }
        chunks.push(MapChunk {
            id: u32::from(sf_map::CHUNK_OBJECT),
            slot: 0,
            base_id: sf_map::CHUNK_OBJECT,
            version: 5,
            flags: 0,
            payload: records,
        });
    }
    MapDocument {
        header: Some(MapHeader {
            magic: sf_io::chunkfile::MAGIC,
            version: sf_map::MAP_CONTAINER_VERSION,
            x: sf_map::MAP_FILE_TYPE,
            y: 1,
            pad: 0,
        }),
        chunks,
        views: sf_map::MapViews::default(),
        notes: Vec::new(),
        path: String::new(),
    }
    .encode()
}

/// A quest with one "reach a place" objective, added to the first campaign platform's book (its
/// script is copied into the mod first, so the game's own quests stay).
fn seed_quest(
    folder: &Path,
    display_name: &str,
    map_path: &Path,
    install: &Path,
) -> Result<Vec<PathBuf>, String> {
    use crate::campaign::quest::{self, Goal, Objective, QuestBook};

    let data = crate::campaign::data::CampaignData::load(install, Some(folder))
        .map_err(|e| format!("the quest: {e}"))?;
    let platform = data
        .platforms
        .iter()
        .filter(|(_, row)| row.kind == 1 && !row.file.trim().is_empty())
        .map(|(id, _)| *id)
        .next()
        .or_else(|| data.platform_order.first().copied())
        .ok_or_else(|| "the quest: the game folder has no campaign platform".to_string())?;
    let previous = QuestBook::new(platform);
    let mut book = QuestBook::new(platform);
    let table: BTreeSet<u32> = data.quests.keys().copied().collect();
    let id = book.add_quest(&table, &format!("Welcome to {display_name}"));
    if let Some(quest) = book.quest_mut(id) {
        quest.description =
            "This first quest is part of the starter kit: edit it, or remove it, in the Campaign \
             tab."
                .to_string();
        quest.objectives.push(Objective {
            text: "Walk to the middle of the map".to_string(),
            goal: Goal::Reach {
                x: SAMPLE_SIDE / 2,
                y: SAMPLE_SIDE / 2,
                range: 4,
            },
            text_id: 0,
            line_id: 0,
            answer_id: 0,
        });
    }
    let facts = quest::map_facts(Some(map_path), BTreeSet::new());
    let written = quest::write_book(&data, &mut book, &previous, &facts)
        .map_err(|e| format!("the quest: {e}"))?;
    Ok(written.files)
}

/// A copied race: the Factions wizard's own copy, written as the mod's table overlays.
fn seed_faction(folder: &Path, install: &Path) -> Result<Vec<PathBuf>, String> {
    let mut doc = TableDoc::load_install(install).map_err(|e| format!("the faction: {e}"))?;
    let source = doc
        .keys(crate::catalog::kinds::RACES)
        .into_iter()
        .find(|key| (1..=5).contains(key))
        .ok_or_else(|| "the faction: the game data has no playable race to copy".to_string())?;
    let source = u8::try_from(source).map_err(|_| "the faction: bad race id".to_string())?;
    crate::dbedit::factions::copy_faction(&mut doc, source)?;
    write_overlays(folder, &doc)
}

/// A first spell row whose mana cost is raised: a real spell edit the Spells editor opens.
fn seed_spell(folder: &Path, install: &Path) -> Result<Vec<PathBuf>, String> {
    let mut doc = TableDoc::load_install(install).map_err(|e| format!("the spell: {e}"))?;
    let key = doc
        .keys(crate::catalog::kinds::SPELLS)
        .first()
        .copied()
        .ok_or_else(|| "the spell: the game data has no spell row".to_string())?;
    let mana = doc
        .value_of(crate::catalog::kinds::SPELLS, key, "ManaUsage")
        .and_then(|value| value.as_u64())
        .unwrap_or(10);
    doc.set_field(
        crate::catalog::kinds::SPELLS,
        key,
        "ManaUsage",
        json!(mana.saturating_add(5).min(u64::from(u16::MAX))),
    )
    .map_err(|e| format!("the spell: {e}"))?;
    write_overlays(folder, &doc)
}

/// A copy of the first unit with a stronger armour value: "a stronger version of this unit" in
/// the Game data editor's own words.
fn seed_unit(folder: &Path, install: &Path) -> Result<Vec<PathBuf>, String> {
    let units = crate::catalog::kinds::UNITS;
    let mut doc = TableDoc::load_install(install).map_err(|e| format!("the unit: {e}"))?;
    let key = doc
        .keys(units)
        .first()
        .copied()
        .ok_or_else(|| "the unit: the game data has no unit row".to_string())?;
    let copy = doc
        .duplicate_row(units, key)
        .map_err(|e| format!("the unit: {e}"))?;
    if let Some(armour) = doc.value_of(units, copy, "ACBase").and_then(|v| v.as_u64()) {
        doc.set_field(
            units,
            copy,
            "ACBase",
            json!(armour.saturating_add(5).min(u64::from(u16::MAX))),
        )
        .map_err(|e| format!("the unit: {e}"))?;
    }
    write_overlays(folder, &doc)
}

/// Write the document's edits as `data/<chunk>.json` overlays into the project's folder.
fn write_overlays(folder: &Path, doc: &TableDoc) -> Result<Vec<PathBuf>, String> {
    let data = folder.join("data");
    std::fs::create_dir_all(&data).map_err(|e| format!("{}: {e}", data.display()))?;
    let mut out = Vec::new();
    for (chunk, text) in crate::dbedit::overlay::overlay_files(doc.doc_edits()) {
        let path = data.join(format!("{chunk}.json"));
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        out.push(path);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-hub-seed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_sample_map_reads_back_with_its_ground_heights_start_point_and_unit() {
        let bytes = sample_map(64, 2);
        let doc = sf_map::MapDocument::parse(&bytes).expect("the sample map parses");
        let tile = doc.tile_layer_chunk().expect("a tile layer");
        let view = doc.views.tile_layer.as_ref().expect("the tiles decode");
        assert_eq!(view.map_size, 64);
        assert_eq!(view.tiles.len(), 64 * 64);
        assert!(view.tiles.iter().all(|tile| *tile == SAMPLE_TILE));
        assert_eq!(doc.views.slots.len(), 64, "one height row per row");
        assert_eq!(doc.height_field().map(|h| h.len()), Some(64 * 64));
        assert!(doc
            .height_field()
            .is_some_and(|h| h.iter().all(|v| *v == 0)));
        assert_eq!(doc.views.start_points.len(), 1);
        assert_eq!(doc.views.objects.len(), 2);
        assert_eq!(tile.version, 6);
        // The map writes and re-reads unchanged (the document preserves every payload).
        let again = sf_map::MapDocument::parse(&bytes).expect("parse again");
        assert_eq!(again.chunks.len(), doc.chunks.len());
    }

    /// The New map dialog's writer: a chosen side, ground, flat height and climate read back
    /// through the same document the editor loads.
    #[test]
    fn an_empty_map_reads_back_with_its_side_ground_height_and_climate() {
        let bytes = empty_map(256, 12, 40, 3);
        let doc = sf_map::MapDocument::parse(&bytes).expect("the empty map parses");
        let view = doc.views.tile_layer.as_ref().expect("a tile layer");
        assert_eq!(view.map_size, 256);
        assert!(view.tiles.iter().all(|tile| *tile == 12));
        let heights = doc.height_field().expect("a height field");
        assert_eq!(heights.len(), 256 * 256);
        assert!(heights.iter().all(|height| *height == 40));
        assert_eq!(
            doc.views
                .settings
                .as_ref()
                .and_then(|settings| settings.weather),
            Some(3)
        );
        assert_eq!(doc.views.start_points.len(), 1);
        assert!(doc.views.objects.is_empty(), "an empty map places nothing");
        // Tile 0 is the void: the writer keeps a real ground.
        let kept = sf_map::MapDocument::parse(&empty_map(32, 0, 0, 0)).expect("parses");
        assert!(kept
            .views
            .tile_layer
            .as_ref()
            .is_some_and(|view| view.tiles.iter().all(|tile| *tile == 1)));
    }

    /// The sample map's unit is a row of the shipped unit table with a creature, so the game's
    /// loader places it (an id the table lacks is dropped without a word; the editor's Play proof,
    /// `hub25_play.scn`, found the first version doing that).
    #[test]
    fn the_sample_unit_is_a_shipped_unit_the_game_places() {
        let Some(install) = install() else {
            return;
        };
        let cff = crate::install::data_dir(&install).join("GameData.cff");
        let database = sf_data::Database::load(&cff).expect("the shipped database");
        let catalog = sf_game::UnitCatalog::from_database(&database);
        assert!(
            catalog
                .build_figure(SAMPLE_UNIT, sf_game::Cell::new(1, 1), 0, 0)
                .is_some(),
            "unit {SAMPLE_UNIT} builds"
        );
    }

    /// Every template's own content builds over the real game folder: a copied race, a raised
    /// spell row and a copied unit. Each is the editor's own overlay writer, so the files parse
    /// back through the durability check's reader.
    #[test]
    fn the_data_templates_seed_rows_that_parse() {
        let Some(install) = install() else {
            return;
        };
        for (template, expect_data) in [
            (Template::Faction, true),
            (Template::Spell, true),
            (Template::Rebalance, true),
            (Template::CampaignMap, false),
        ] {
            let folder = scratch(&format!("data-{:?}", template));
            let mut state = crate::ui::start::NewProjectState::new(folder.clone(), template);
            state.name = format!("Hub Seed {:?}", template);
            let request = state.check().expect("a fresh folder is fine");
            let seeded = seed(&request, Some(&install));
            assert!(seeded.notes.is_empty(), "{template:?}: {:?}", seeded.notes);
            assert!(seeded.map.is_some(), "{template:?}: no sample map");
            assert_eq!(
                folder.join("data").is_dir(),
                expect_data,
                "{template:?}: data folder"
            );
            let census = crate::hub::census::read(Some(&folder));
            assert_eq!(census.maps, 1, "{template:?}");
            // The one placed unit, plus the copied unit row the Rebalance template writes.
            let units = if template == Template::Rebalance {
                2
            } else {
                1
            };
            assert_eq!(census.units, units, "{template:?}: units");
            assert!(census.notes.is_empty(), "{template:?}: {:?}", census.notes);
            if expect_data {
                let mut parsed = 0usize;
                if let Ok(entries) = std::fs::read_dir(folder.join("data")) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if let Some(chunk) = name
                            .strip_suffix(".json")
                            .and_then(|id| id.parse::<u16>().ok())
                        {
                            let bytes = std::fs::read(entry.path()).expect("overlay");
                            assert!(
                                sf_mod::TextOverlay::parse(chunk, &bytes).is_ok(),
                                "{template:?}: {name} does not read back"
                            );
                            parsed += 1;
                        }
                    }
                }
                assert!(parsed >= 1, "{template:?}: no overlay");
            }
            let _ = std::fs::remove_dir_all(&folder);
        }
    }

    /// A quest template seeds a map and a quest; it needs the install's database, so the test
    /// skips without one (the corpus rule).
    #[test]
    fn a_quest_template_seeds_a_map_and_a_quest() {
        let Some(install) = install() else {
            return;
        };
        let folder = scratch("quest");
        let mut state = crate::ui::start::NewProjectState::new(folder.clone(), Template::Quest);
        state.name = "Hub Seed Quest".to_string();
        let request = state.check().expect("a fresh folder is fine");
        let seeded = seed(&request, Some(&install));
        assert!(seeded.notes.is_empty(), "{:?}", seeded.notes);
        let map = seeded.map.as_ref().expect("a sample map");
        assert!(map.is_file());
        assert!(seeded
            .content
            .iter()
            .any(|(path, kind)| path.ends_with("_sample.map") && kind == "map"));
        assert!(folder.join("data/2061.json").is_file());
        assert!(folder.join("data/2016.json").is_file());
        assert!(seeded
            .files
            .iter()
            .any(|path| path.extension().is_some_and(|e| e == "lua")));
        let census = crate::hub::census::read(Some(&folder));
        assert_eq!(census.maps, 1);
        assert_eq!(census.units, 1);
        assert!(census.quests >= 1);
        assert!(census.scripts >= 1);
        assert!(census.notes.is_empty(), "{:?}", census.notes);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The Blank template still makes an empty project: it promises one.
    #[test]
    fn a_blank_template_seeds_nothing() {
        let folder = scratch("blank");
        let mut state = crate::ui::start::NewProjectState::new(folder.clone(), Template::Blank);
        state.name = "Hub Seed Blank".to_string();
        let request = state.check().expect("a fresh folder is fine");
        let seeded = seed(&request, install().as_deref());
        assert!(seeded.files.is_empty());
        assert!(seeded.content.is_empty());
        assert!(seeded.map.is_none());
        assert!(
            !folder.exists() || std::fs::read_dir(&folder).map(|d| d.count()).unwrap_or(0) == 0
        );
        let _ = std::fs::remove_dir_all(&folder);
    }
}
