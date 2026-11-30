// SPDX-License-Identifier: GPL-3.0-or-later
//! The save census: walk a corpus of `.sav` files, parse and classify every one, and
//! report the preservation numbers as measurements (`docs/PARITY.md` §2, the F axis).
//!
//! Read semantics, stated once and inherited by every number this module produces:
//!
//! * the population is every file whose extension is `.sav` (case-insensitive) under the
//!   given root, walked recursively with a depth bound;
//! * `files` counts **files walked**, and `distinct_images` counts **distinct file images**
//!   by FNV-1a of the whole file (`sf_core::hash::fnv1a64`). The retail install carries
//!   the same save twice (the doubled shard tree), so the two numbers differ and both are
//!   reported — never blended;
//! * a file that does not parse is a **row with a `failure`**, not an exception and not a
//!   silent omission: the walk continues so the zero-failure count is meaningful;
//! * `reseal_identical` is the writer rule's proof, measured per file.

use std::path::{Path, PathBuf};

use sf_core::error::{Error, ErrorKind, R};
use sf_core::hash::fnv1a64;

use crate::charsave::ItemLaneStats;
use crate::save::{SaveFile, SaveKind};

/// How deep the walk goes before it stops descending.
const MAX_DEPTH: usize = 16;

/// One file's census row.
#[derive(Clone, Debug)]
pub struct SaveFileCensus {
    pub path: String,
    pub file_bytes: u64,
    /// FNV-1a of the whole file, for distinct-image counting.
    pub digest: u64,
    pub kind: SaveKind,
    pub container_version: u32,
    /// The header `fileType` word, verbatim.
    pub header_file_type: u32,
    /// Whether that word agrees with the class the inventory decided (a measurement, not
    /// a gate: the retail char saves disagree in 7 of 19 files).
    pub header_word_matches: bool,
    pub chunks: usize,
    pub chunk_ids: Vec<u32>,
    pub zlib_chunks: usize,
    pub stored_payload_bytes: u64,
    pub decoded_payload_bytes: u64,
    pub nested_containers: usize,
    /// Nested-container offsets inside their outer payloads, for the closure measurement.
    pub nested_offsets: Vec<usize>,
    // char-save fields
    pub hero_level: Option<u8>,
    pub hero_xp: Option<u32>,
    pub hero_copper: Option<u32>,
    pub hero_silver: Option<u32>,
    pub hero_gold: Option<u32>,
    pub hero_ability_points: Option<u8>,
    pub hero_stat_points: Option<u8>,
    pub item_records: Option<usize>,
    pub hero_payload_trailing: Option<usize>,
    pub hero_triplet_repeated: Option<bool>,
    pub hero_caps_hold: Option<bool>,
    pub hero_word_0: Option<u32>,
    pub item_lanes: Option<[ItemLaneStats; crate::charsave::ITEM_WORDS]>,
    /// The item-id lane of every record, in record order (`0` = the empty marker). The
    /// decoded lane is [`crate::charsave::ITEM_ID_LANE`]; the census records the raw values
    /// so a corpus test can measure their membership in the shipped item table without the
    /// census having to load `GameData.cff` itself.
    pub item_ids: Option<Vec<u16>>,
    // map-save fields
    pub map_avatar_level: Option<u8>,
    pub map_path: Option<String>,
    pub map_label: Option<String>,
    pub map_gd_x: Option<u32>,
    pub map_gd_y: Option<u32>,
    /// Which display-export encoding the save declared: `Some(GdGrid::Empty)` for the three
    /// retail saves that captured no frame, `Some(GdGrid::Square128)` for a 128 × 128 block.
    pub map_gd_grid: Option<crate::mapinfo::GdGrid>,
    /// The sixteen save-info equipment slot words: item ids of the saving figure's
    /// `SF_FigRecord + 0x96` array (`0` = empty). `mapinfo`'s docs carry the evidence.
    pub map_equipment: Option<[u16; crate::mapinfo::EQUIPMENT_SLOT_COUNT]>,
    /// How many of those slots carry an item id (6 on the golden save, at most 7 across the
    /// corpus; slots 7..15 are empty in every sample measured).
    pub map_equipment_used: Option<usize>,
    /// The player-DB `InventoryEquip` record count, when the map save's player database
    /// decodes (`crate::playerdb`). `None` for a char save, an unknown save, or a map save
    /// whose slot-0 `0x24` chunk carries no decodable `InventoryEquip` chunk.
    pub player_db_records: Option<usize>,
    /// Every chunk occurrence in the save's container tree — the D21c "variables parsed"
    /// count (`crate::variables`).
    pub variables: usize,
    /// How many of those are parsed but not interpreted (`VariableSemantics::Unknown`).
    pub unknown_variables: usize,
    /// How many `0x24`-family chunks held a confirmed nested container, and how many did not.
    pub containers: usize,
    pub unparsed_containers: usize,
    // preservation
    pub typed_bytes: u64,
    pub unknown_bytes: u64,
    pub coverage_exact: bool,
    pub reseal_identical: bool,
    pub failure: Option<String>,
}

impl SaveFileCensus {
    /// Whether the row walked clean: it parsed, classified and re-sealed byte-identically.
    pub fn is_ok(&self) -> bool {
        self.failure.is_none()
    }
}

/// The aggregate census of a root.
#[derive(Clone, Debug)]
pub struct SaveCensus {
    pub root: String,
    pub files: Vec<SaveFileCensus>,
    pub failures: Vec<String>,
}

impl SaveCensus {
    /// Files walked (with duplicates).
    pub fn files_walked(&self) -> usize {
        self.files.len()
    }

    /// Distinct file images by whole-file digest.
    pub fn distinct_images(&self) -> usize {
        let mut seen: Vec<u64> = self.files.iter().map(|f| f.digest).collect();
        seen.sort_unstable();
        seen.dedup();
        seen.len()
    }

    /// Rows that walked clean.
    pub fn ok(&self) -> usize {
        self.files.iter().filter(|f| f.is_ok()).count()
    }

    /// Rows classified as char saves.
    pub fn char_saves(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.kind == SaveKind::Char)
            .count()
    }

    /// Rows classified as map saves.
    pub fn map_saves(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.kind == SaveKind::Map)
            .count()
    }

    /// Rows that classified as `Unknown`.
    pub fn unknown(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.kind == SaveKind::Unknown)
            .count()
    }

    /// Char saves whose hero block decoded (every documented field readable).
    pub fn decoded_char_saves(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.item_records.is_some() && f.hero_level.is_some())
            .count()
    }

    /// Char saves that re-sealed byte-identically.
    pub fn reseal_identical(&self) -> usize {
        self.files.iter().filter(|f| f.reseal_identical).count()
    }

    /// Files whose coverage partition is exact.
    pub fn coverage_exact(&self) -> usize {
        self.files.iter().filter(|f| f.coverage_exact).count()
    }

    /// Total decoded payload bytes across the walked files.
    pub fn decoded_payload_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.decoded_payload_bytes).sum()
    }

    /// Total stored payload bytes across the walked files.
    pub fn stored_payload_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.stored_payload_bytes).sum()
    }

    /// Distinct nested-container offsets, ascending — the structural closure measurement.
    pub fn nested_offset_values(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self
            .files
            .iter()
            .flat_map(|f| f.nested_offsets.iter().copied())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Files whose hero block reports the `+0x55` triplet repeated at `+0x5D/+0x61/+0x63`.
    pub fn triplet_repeated(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.hero_triplet_repeated == Some(true))
            .count()
    }

    /// Files whose resistances cap at 30 and speeds at 100.
    pub fn caps_hold(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.hero_caps_hold == Some(true))
            .count()
    }

    /// Files whose hero `+0x00` reads 100.
    pub fn word_0_is_100(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.hero_word_0 == Some(100))
            .count()
    }

    /// Char saves with no bytes after the last item record.
    pub fn hero_payload_closed(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.hero_payload_trailing == Some(0))
            .count()
    }

    /// Every item-id lane value seen across the walked char saves, in file order.
    ///
    /// The raw lane (`0` = the measured empty marker), so a caller can measure membership
    /// in the shipped item table and count the empties from one pass.
    pub fn item_id_values(&self) -> Vec<u16> {
        self.files
            .iter()
            .filter_map(|f| f.item_ids.as_ref())
            .flatten()
            .copied()
            .collect()
    }

    /// How many item records carry the empty marker `0` in the item-id lane.
    pub fn item_id_empty_total(&self) -> usize {
        self.item_id_values().iter().filter(|v| **v == 0).count()
    }

    /// Map saves whose player database decoded (`crate::playerdb`).
    pub fn map_saves_with_player_db(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.player_db_records.is_some())
            .count()
    }

    /// The total player-DB `InventoryEquip` records across the walked files.
    pub fn player_db_records_total(&self) -> usize {
        self.files.iter().filter_map(|f| f.player_db_records).sum()
    }

    /// Total save-info equipment slots that carry an item id, across the walked map
    /// saves - the population behind "six of sixteen slots used on the golden save, seven at
    /// most" (semantics: slots × saves, not items; the same item id may sit in one slot of
    /// many saves).
    pub fn map_equipment_used_total(&self) -> usize {
        self.files.iter().filter_map(|f| f.map_equipment_used).sum()
    }

    /// Every variable parsed across the walked files (chunk occurrences, both depths).
    pub fn variables_total(&self) -> usize {
        self.files.iter().map(|f| f.variables).sum()
    }

    /// Variables parsed but not interpreted, across the walked files.
    pub fn unknown_variables_total(&self) -> usize {
        self.files.iter().map(|f| f.unknown_variables).sum()
    }

    /// `0x24`-family chunks that did not hold a confirmed nested container. Zero on every
    /// retail file measured; a non-zero value names a file the census could not descend into.
    pub fn unparsed_containers_total(&self) -> usize {
        self.files.iter().map(|f| f.unparsed_containers).sum()
    }

    /// Files that carry a display export (`Some(GdGrid::Square128)`).
    pub fn files_with_a_frame(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.map_gd_grid == Some(crate::mapinfo::GdGrid::Square128))
            .count()
    }

    /// Files whose save-info states `gdX = gdY = 0` and stores no frame.
    pub fn files_without_a_frame(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.map_gd_grid == Some(crate::mapinfo::GdGrid::Empty))
            .count()
    }
}

/// Census a file or a directory of saves.
pub fn census(root: &Path) -> Result<SaveCensus, String> {
    let mut paths: Vec<PathBuf> = Vec::new();
    if root.is_file() {
        paths.push(root.to_path_buf());
    } else if root.is_dir() {
        collect(root, &mut paths, 0);
    } else {
        return Err(format!(
            "{} is neither a file nor a directory",
            root.display()
        ));
    }
    paths.sort();
    let mut rows = Vec::with_capacity(paths.len());
    let mut failures = Vec::new();
    for path in &paths {
        match census_file(path) {
            Ok(row) => rows.push(row),
            Err(e) => failures.push(e),
        }
    }
    Ok(SaveCensus {
        root: root.to_string_lossy().into_owned(),
        files: rows,
        failures,
    })
}

/// Census one file. A read failure or a parse failure is a named failure, never a panic.
fn census_file(path: &Path) -> Result<SaveFileCensus, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    census_bytes(path, &bytes)
}

/// Census one in-memory image (the same code path the test suite uses).
pub fn census_bytes(path: &Path, bytes: &[u8]) -> Result<SaveFileCensus, String> {
    let file_bytes = bytes.len() as u64;
    let digest = fnv1a64(bytes);
    let mut row = SaveFileCensus {
        path: path.to_string_lossy().into_owned(),
        file_bytes,
        digest,
        kind: SaveKind::Unknown,
        container_version: 0,
        header_file_type: 0,
        header_word_matches: false,
        chunks: 0,
        chunk_ids: Vec::new(),
        zlib_chunks: 0,
        stored_payload_bytes: 0,
        decoded_payload_bytes: 0,
        nested_containers: 0,
        nested_offsets: Vec::new(),
        hero_level: None,
        hero_xp: None,
        hero_copper: None,
        hero_silver: None,
        hero_gold: None,
        hero_ability_points: None,
        hero_stat_points: None,
        item_records: None,
        hero_payload_trailing: None,
        hero_triplet_repeated: None,
        hero_caps_hold: None,
        hero_word_0: None,
        item_lanes: None,
        item_ids: None,
        map_avatar_level: None,
        map_path: None,
        map_label: None,
        map_gd_x: None,
        map_gd_y: None,
        map_gd_grid: None,
        map_equipment: None,
        map_equipment_used: None,
        player_db_records: None,
        variables: 0,
        unknown_variables: 0,
        containers: 0,
        unparsed_containers: 0,
        typed_bytes: 0,
        unknown_bytes: 0,
        coverage_exact: false,
        reseal_identical: false,
        failure: None,
    };

    let save = match SaveFile::parse(bytes) {
        Ok(s) => s,
        Err(e) => {
            row.failure = Some(format!("parse: {e}"));
            return Ok(row);
        }
    };
    row.kind = save.kind;
    row.container_version = save.header.version;
    row.header_file_type = save.header.y;
    row.header_word_matches = save.header_word_matches_class();
    row.chunks = save.chunks.len();
    let mut ids: Vec<u32> = save.chunks.iter().map(|c| c.id).collect();
    ids.sort_unstable();
    ids.dedup();
    row.chunk_ids = ids;
    row.zlib_chunks = save.chunks.iter().filter(|c| c.flags & 1 == 1).count();
    row.stored_payload_bytes = save.chunks.iter().map(|c| u64::from(c.data_size)).sum();
    row.decoded_payload_bytes = save.chunks.iter().map(|c| c.payload.len() as u64).sum();
    row.nested_containers = save.nested.len();
    row.nested_offsets = save.nested.iter().map(|n| n.at).collect();

    if let Some(cs) = save.char_save() {
        row.hero_level = Some(cs.hero.level);
        row.hero_xp = Some(cs.hero.xp);
        row.hero_copper = Some(cs.hero.copper);
        row.hero_silver = Some(cs.hero.silver);
        row.hero_gold = Some(cs.hero.gold);
        row.hero_ability_points = Some(cs.hero.ability_points);
        row.hero_stat_points = Some(cs.hero.stat_points);
        row.item_records = Some(cs.item_count());
        row.hero_payload_trailing = Some(cs.offsets.trailing);
        row.hero_triplet_repeated = Some(cs.hero.triplet_is_repeated());
        row.hero_caps_hold = Some(cs.hero.caps_hold());
        row.hero_word_0 = Some(cs.hero.word_0);
        row.item_lanes = cs.lane_census();
        row.item_ids = Some(cs.item_ids());
    }
    if let Some(info) = save.map_info() {
        row.map_avatar_level = Some(info.avatar_level);
        row.map_path = Some(info.map_path.text.clone());
        row.map_label = Some(info.label.text.clone());
        row.map_gd_x = Some(info.gd_x);
        row.map_gd_y = Some(info.gd_y);
        row.map_gd_grid = Some(info.gd_grid);
        row.map_equipment = Some(info.equipment);
        row.map_equipment_used = Some(info.equipment_used());
    }
    if let Some(db) = save.player_db() {
        row.player_db_records = Some(db.record_count());
    }
    let variables = save.variables();
    row.variables = variables.total();
    row.unknown_variables = variables.unknown();
    row.containers = variables.containers;
    row.unparsed_containers = variables.unparsed_containers;

    let (typed, unknown) = save.coverage_totals();
    row.typed_bytes = typed;
    row.unknown_bytes = unknown;
    row.coverage_exact = save.coverage_is_exact();
    row.reseal_identical = match save.reseal() {
        Ok(out) => out == bytes,
        Err(e) => {
            row.failure = Some(format!("reseal: {e}"));
            return Ok(row);
        }
    };
    Ok(row)
}

/// Recursively collect `.sav` files, case-insensitively.
fn collect(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out, depth.saturating_add(1));
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
        {
            out.push(path);
        }
    }
}

/// The census of a directory or a single file, as an `R` for callers that want an error
/// instead of a failure list.
pub fn census_r(root: &Path) -> R<SaveCensus> {
    census(root).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("save census of {}", root.display()))
            .context(e)
    })
}
