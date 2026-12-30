// SPDX-License-Identifier: GPL-3.0-or-later
//! The opened map: the source bytes, the parsed document and the editable height field.
//!
//! # Why the bytes are kept
//!
//! [`sf_map::MapWriter::write_edited`] re-encodes only the chunks an edit touches and copies
//! every other chunk's *stored* bytes from the source file, so it needs the file's bytes, not
//! only the parsed document. The editor therefore reads a map once, keeps the bytes beside the
//! document, and hands both to the writer on every save.
//!
//! # What is editable
//!
//! * the **height field** (`(row << 16) | 6` chunks, `docs/spec/MAP-01.md` MAP-01-02), which the
//!   height brush writes;
//! * the **tile layer** (chunk `0x2`, one byte per cell, an index into the map's tile table),
//!   which the paint brush writes ([`super::paint::TileGrid`]);
//! * the **starting buildings** (chunk `0xB`, RTS-01-41), which the start-buildings panel writes
//!   ([`super::startbuildings::StartBuildingList`]);
//! * the **water sources** (chunk `0x28`, MAP-01-10), whose depth the Water tool moves
//!   ([`super::water::WaterList`]);
//! * the **minimap overview** (chunk `0x35`), which the panel regenerates from the tiles and the
//!   map's ground colours and a save writes only after that button ([`super::minimap`]).
//!
//! All of it goes out in one save: the cell edits through [`MapEdit`], the chunk lists through a
//! [`ChunkEdit`]. A map that lacks 0xB gets one added when the author places a building; a map
//! whose list the author emptied gets an empty payload (the engine places nothing).
//!
//! # Saving
//!
//! The editor never writes over the file it opened: the original is the install's or the
//! corpus's, and a mod must not edit the game's own data. [`OpenMap::save_to`] refuses a path
//! that names the source file, and the caller picks a destination in the project folder.

use std::path::{Path, PathBuf};

use sf_map::{is_compressed, ChunkEdit, MapDocument, MapEdit, MapWriter, WriteReport};

use super::climate;
use super::minimap;
use super::paint::{PaintBrush, PaintError, TileChange, TileGrid};
use super::passability::TileTable;
use super::startbuildings::{StartBuildingList, CHUNK_ID as BUILDING_CHUNK};
use super::water::{self, WaterList};

/// The largest map file the editor reads, in bytes. The corpus's largest map is 651 KiB
/// (`Coop_Megamap_Illumi_rpg.map`); a file past this is not a map.
pub const MAX_MAP_BYTES: u64 = 64 * 1024 * 1024;

/// The version a `0x28` chunk is written with when the map carries none and the author placed a
/// body (the layout is the same in every shipped version; [`water::CHUNK_ID`]'s payload is a
/// count and 7-byte records).
pub const NEW_WATER_CHUNK_VERSION: u16 = 1;

/// What went wrong opening or saving a map.
#[derive(Debug)]
pub enum MapError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    TooLarge {
        path: PathBuf,
        bytes: u64,
    },
    Parse {
        path: PathBuf,
        message: String,
    },
    /// The map has no tile layer, so its side (and its height rows) are unknown.
    NoTileLayer {
        path: PathBuf,
    },
    /// The destination is the file the map was opened from (the install's or the corpus's own
    /// copy is never overwritten).
    RefusedSource {
        path: PathBuf,
    },
    /// The writer refused the edit.
    Write(sf_map::WriteError),
}

impl std::fmt::Display for MapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MapError::Io { path, source } => write!(f, "{}: {source}", path.display()),
            MapError::TooLarge { path, bytes } => write!(
                f,
                "{}: {bytes} bytes is larger than the {MAX_MAP_BYTES}-byte map limit",
                path.display()
            ),
            MapError::Parse { path, message } => write!(f, "{}: {message}", path.display()),
            MapError::NoTileLayer { path } => {
                write!(f, "{}: the map carries no tile layer", path.display())
            }
            MapError::RefusedSource { path } => write!(
                f,
                "{}: the map was opened from this file; save to another path (the original is \
                 never overwritten)",
                path.display()
            ),
            MapError::Write(e) => write!(f, "the writer refused the map: {e}"),
        }
    }
}

impl std::error::Error for MapError {}

/// A map open in the editor.
pub struct OpenMap {
    /// The file the map was read from (never written).
    pub source: PathBuf,
    /// The source file's bytes, as read (the writer's input).
    source_bytes: Vec<u8>,
    /// The parsed document (the writer's view of the chunks; its tile layer follows the paint
    /// brush, so the tiling view draws unsaved cells too).
    doc: MapDocument,
    /// Cells per side.
    side: u16,
    /// The editable height field, row-major (`y * side + x`), raw engine units.
    heights: Vec<u16>,
    /// The cells a height stroke changed since the last save (the file is rewritten from the
    /// source plus every changed cell).
    changed: Vec<(u16, u16)>,
    /// The editable tile layer.
    tiles: TileGrid,
    /// The tile layer as the file holds it: what a save compares against.
    source_tiles: Vec<u8>,
    /// The editable starting-buildings list (chunk `0xB`, RTS-01-41).
    buildings: StartBuildingList,
    /// The `0xB` chunk the list was read from: version, payload, stored-compressed. `None` when
    /// the map carries none, so a save adds the chunk instead of replacing it.
    building_source: Option<(u16, Vec<u8>, bool)>,
    /// The editable water list (chunk `0x28`, MAP-01-10).
    water: WaterList,
    /// The `0x28` chunk the list was read from: version, payload, stored-compressed. `None` when
    /// the map carries none (the editor then offers no body to edit).
    water_source: Option<(u16, Vec<u8>, bool)>,
    /// The minimap overview (chunk `0x35`) a save writes: `None` when the map carries none or
    /// nothing the raster is built from changed.
    minimap_edit: Option<(u16, Vec<u8>, bool)>,
    /// The `0x35` chunk as the file holds it (version, payload, stored-compressed).
    minimap_source: Option<(u16, Vec<u8>, bool)>,
    /// The `0x1F40` settings chunk as the file holds it (version, payload, stored-compressed).
    climate_source: Option<(u16, Vec<u8>, bool)>,
    /// The settings payload with the climate the panel picked, when it differs from the file's.
    climate_payload: Option<Vec<u8>>,
    /// The placement chunks (`0xC`, `0x1D`, `0x1E`, `0x23`, `0x37`) the place editor's records
    /// owe a save: the chunk edits `crate::place` computed when its records changed.
    placement_chunks: Vec<ChunkEdit>,
}

impl OpenMap {
    /// Read `path` and take it on.
    pub fn open(path: &Path) -> Result<OpenMap, MapError> {
        let meta = std::fs::metadata(path).map_err(|source| MapError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if meta.len() > MAX_MAP_BYTES {
            return Err(MapError::TooLarge {
                path: path.to_path_buf(),
                bytes: meta.len(),
            });
        }
        let bytes = std::fs::read(path).map_err(|source| MapError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_bytes(path, bytes)
    }

    /// Take on a map already read (a scripted run, a test).
    pub fn from_bytes(path: &Path, bytes: Vec<u8>) -> Result<OpenMap, MapError> {
        let doc = MapDocument::parse(&bytes).map_err(|e| MapError::Parse {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?;
        let side = doc
            .views
            .tile_layer
            .as_ref()
            .map(|l| l.map_size)
            .ok_or_else(|| MapError::NoTileLayer {
                path: path.to_path_buf(),
            })?;
        let heights = doc.height_field().ok_or_else(|| MapError::Parse {
            path: path.to_path_buf(),
            message: "the map's height rows do not cover its side".to_string(),
        })?;
        let tiles = TileGrid::from_document(&doc).ok_or_else(|| MapError::NoTileLayer {
            path: path.to_path_buf(),
        })?;
        let source_tiles = tiles.tiles().to_vec();
        let buildings = StartBuildingList::from_document(&doc).unwrap_or_default();
        let building_source = doc
            .chunks_with(BUILDING_CHUNK)
            .into_iter()
            .find(|c| c.version == buildings.version())
            .map(|c| (c.version, c.payload.clone(), is_compressed(c)));
        let water_source = doc
            .chunks_with(water::CHUNK_ID)
            .into_iter()
            .next()
            .map(|c| (c.version, c.payload.clone(), is_compressed(c)));
        let water = WaterList::from_document(&doc).unwrap_or_default();
        let minimap_source = doc
            .chunks_with(minimap::CHUNK_ID)
            .into_iter()
            .next()
            .map(|c| (c.version, c.payload.clone(), is_compressed(c)));
        let climate_source = doc
            .chunks_with(climate::CHUNK_ID)
            .into_iter()
            .next()
            .map(|c| (c.version, c.payload.clone(), is_compressed(c)));
        Ok(OpenMap {
            source: path.to_path_buf(),
            source_bytes: bytes,
            doc,
            side,
            heights,
            changed: Vec::new(),
            tiles,
            source_tiles,
            buildings,
            building_source,
            water,
            water_source,
            minimap_edit: None,
            minimap_source,
            climate_source,
            climate_payload: None,
            placement_chunks: Vec::new(),
        })
    }

    /// Cells per side.
    pub fn side(&self) -> u16 {
        self.side
    }

    /// The parsed document (the tile layer, the chunks, the map's own objects).
    pub fn document(&self) -> &MapDocument {
        &self.doc
    }

    /// The document, to keep its typed views equal to an editor's records (the place editor
    /// writes its records into `objects`, `world_objects`, `specials`, `portals` and
    /// `start_points` so a scene build draws them where they now stand).
    pub fn document_mut(&mut self) -> &mut MapDocument {
        &mut self.doc
    }

    /// The bytes the map was read from: the writer's input, and the placement records' source
    /// (`sf_map::project::split` needs them).
    pub fn source_bytes(&self) -> &[u8] {
        &self.source_bytes
    }

    /// The placement chunk edits the map's place editor's records owe a save
    /// (`crate::place::PlaceState::sync` keeps them). Empty when the records match the file.
    #[cfg(test)]
    pub fn placement_chunks(&self) -> &[ChunkEdit] {
        &self.placement_chunks
    }

    /// Apply the placement chunk edits of the families just edited (`crate::place`): every stored
    /// edit naming one of `ids` is replaced by the matching entry of `edits`, or dropped when the
    /// family's records are back to the file's own bytes. A save writes the rest untouched.
    pub fn apply_placement_chunks(&mut self, ids: &[u32], edits: Vec<ChunkEdit>) {
        self.placement_chunks
            .retain(|edit| !ids.contains(&edit.id()));
        self.placement_chunks.extend(edits);
    }

    /// The editable tile layer.
    pub fn tiles(&self) -> &TileGrid {
        &self.tiles
    }

    /// The tile layer as the file holds it: what a save compares against. Public for a caller that
    /// wants to diff without opening the document.
    #[allow(dead_code)]
    pub fn source_tiles(&self) -> &[u8] {
        &self.source_tiles
    }

    /// One tile-brush step. The document's tile layer follows the editable one, so the tiling
    /// view draws cells that are not saved yet. Returns the cells that changed.
    pub fn paint_tiles(
        &mut self,
        brush: &PaintBrush,
        table: &TileTable,
        center: (f32, f32),
    ) -> Result<Vec<TileChange>, PaintError> {
        let changes = self.tiles.paint(brush, table, center)?;
        if !changes.is_empty() {
            self.sync_tile_layer();
        }
        Ok(changes)
    }

    /// Replay a tile stroke on the editable layer (undo or redo).
    pub fn replay_tiles(&mut self, stroke: &[TileChange], undo: bool) {
        self.tiles.replay(stroke, undo);
        self.sync_tile_layer();
    }

    /// Keep the document's tile layer equal to the editable one.
    fn sync_tile_layer(&mut self) {
        if let Some(layer) = self.doc.views.tile_layer.as_mut() {
            layer.tiles = self.tiles.tiles().to_vec();
        }
    }

    /// The editable starting-buildings list (chunk `0xB`, RTS-01-41).
    pub fn start_buildings(&self) -> &StartBuildingList {
        &self.buildings
    }

    /// The starting-buildings list, to edit. A save writes it; a map without a `0xB` chunk gets
    /// one when the list is not empty.
    pub fn start_buildings_mut(&mut self) -> &mut StartBuildingList {
        &mut self.buildings
    }

    /// The `0xB` chunk the list was read from: its version and whether it is stored compressed.
    /// `None` when the map carries no readable chunk.
    pub fn building_source(&self) -> Option<(u16, bool)> {
        self.building_source
            .as_ref()
            .map(|(version, _, compressed)| (*version, *compressed))
    }

    /// How many tile cells differ from the file on disk.
    pub fn changed_tile_cells(&self) -> usize {
        self.tiles.edits_against(&self.source_tiles).len()
    }

    /// Whether the starting-buildings list differs from the file's chunk (or the map has none and
    /// the list places something).
    pub fn buildings_changed(&self) -> bool {
        self.building_chunk_edit().is_some()
    }

    /// The chunk edit a save owes chunk `0xB`: `None` when the bytes and version are the source's,
    /// a [`ChunkEdit::Replace`] for the chunk the list came from, or an `Add` when the map has
    /// none and the list is not empty.
    fn building_chunk_edit(&self) -> Option<ChunkEdit> {
        let payload = self.buildings.encode_payload();
        let version = self.buildings.version();
        match &self.building_source {
            Some((from_version, bytes, compressed)) => {
                if *from_version == version && bytes == &payload {
                    return None;
                }
                Some(ChunkEdit::Replace {
                    id: u32::from(BUILDING_CHUNK),
                    from_version: *from_version,
                    version,
                    payload,
                    compressed: *compressed,
                })
            }
            None if self.buildings.is_empty() => None,
            None => Some(ChunkEdit::Add {
                id: u32::from(BUILDING_CHUNK),
                version,
                payload,
                compressed: true,
            }),
        }
    }

    /// The editable water list (chunk `0x28`, MAP-01-10).
    pub fn water(&self) -> &WaterList {
        &self.water
    }

    /// The `0x28` chunk the water list was read from: its version and whether it is stored
    /// compressed. `None` when the map carries none.
    pub fn water_source(&self) -> Option<(u16, bool)> {
        self.water_source
            .as_ref()
            .map(|(version, _, compressed)| (*version, *compressed))
    }

    /// Change one water body's depth (the level is its seed's ground plus the depth) and keep the
    /// document's own seeds equal to the list, so the viewport floods the edited level.
    pub fn set_water_depth(&mut self, index: usize, depth: u16) -> Result<u16, water::WaterError> {
        let before = self.water.set_depth(index, depth)?;
        self.sync_water();
        Ok(before)
    }

    /// Place a new water body: the seed cell, the depth its basin is flooded by, and the chunk's
    /// `kind` byte (kept verbatim, its meaning not decoded). A map that carries no `0x28` chunk
    /// gets one on the next save. Returns the body's index (last in file order).
    pub fn add_water_body(
        &mut self,
        x: u16,
        y: u16,
        depth: u16,
        kind: u8,
    ) -> Result<usize, water::WaterError> {
        let index = self.water.add(x, y, depth, kind, self.side)?;
        self.sync_water();
        Ok(index)
    }

    /// Take a body out (the undo of a placement); the bodies after it keep their order.
    pub fn remove_water_body(
        &mut self,
        index: usize,
    ) -> Result<water::WaterSource, water::WaterError> {
        let source = self.water.remove(index)?;
        self.sync_water();
        Ok(source)
    }

    /// Put a body back at its index (the redo of a placement).
    pub fn insert_water_body(
        &mut self,
        index: usize,
        source: water::WaterSource,
    ) -> Result<(), water::WaterError> {
        self.water.insert(index, source)?;
        self.sync_water();
        Ok(())
    }

    /// Keep the document's water seeds equal to the editable list (the scene floods them).
    fn sync_water(&mut self) {
        let mut seeds = Vec::with_capacity(self.water.len());
        for s in self.water.sources() {
            seeds.push(sf_map::RegionSeed {
                w0: s.x,
                w1: s.y,
                w2: s.depth,
                b0: s.kind,
            });
        }
        self.doc.views.region_seeds = seeds;
    }

    /// Whether the water list differs from the file's chunk.
    pub fn water_changed(&self) -> bool {
        self.water_chunk_edit().is_some()
    }

    /// The chunk edit a save owes chunk `0x28`: `None` when the payload is the source's, a
    /// [`ChunkEdit::Replace`] for the chunk the list came from, or an [`ChunkEdit::Add`] when the
    /// map carries none and a body was placed (version [`NEW_WATER_CHUNK_VERSION`]).
    fn water_chunk_edit(&self) -> Option<ChunkEdit> {
        let payload = self.water.encode_payload();
        match &self.water_source {
            Some((from_version, bytes, compressed)) => {
                if bytes == &payload {
                    return None;
                }
                Some(ChunkEdit::Replace {
                    id: u32::from(water::CHUNK_ID),
                    from_version: *from_version,
                    version: *from_version,
                    payload,
                    compressed: *compressed,
                })
            }
            None if self.water.is_empty() => None,
            None => Some(ChunkEdit::Add {
                id: u32::from(water::CHUNK_ID),
                version: NEW_WATER_CHUNK_VERSION,
                payload,
                compressed: true,
            }),
        }
    }

    /// Regenerate the minimap raster (chunk `0x35`) from the tile layer and the given per-tile
    /// colours, and keep it for the next save: the labels the chunk's prefix carries are kept,
    /// only the `width × height × 3` picture is replaced ([`minimap::replace_raster`]). Returns
    /// whether the map carries an overview to carry it.
    ///
    /// Nothing regenerates on its own: a save writes a new raster only after this call (the
    /// panel's "Regenerate minimap" button), so an edit never silently replaces the map's own
    /// picture.
    pub fn regenerate_minimap(&mut self, colours: &minimap::TileColours) -> bool {
        let raster = minimap::generate(self.side, self.tiles.tiles(), colours);
        let Some((version, payload, compressed)) = self.minimap_source.clone() else {
            // A map without an overview (every map the editor starts from a chunk-less corpus map
            // keeps none): the game paints such a minimap in its flat default blue, so the
            // overview is written new, as an added chunk (r60 residue).
            self.minimap_edit = Some((
                minimap::NEW_CHUNK_VERSION,
                minimap::new_payload(&raster),
                true,
            ));
            return true;
        };
        self.minimap_edit = Some((
            version,
            minimap::replace_raster(&payload, &raster),
            compressed,
        ));
        true
    }

    /// The minimap raster the map file holds, when it carries one.
    pub fn stored_minimap(&self) -> Option<Vec<u8>> {
        let (_, payload, _) = self.minimap_source.as_ref()?;
        Some(minimap::raster_of(payload))
    }

    /// The raster the last [`OpenMap::regenerate_minimap`] produced.
    pub fn generated_minimap(&self) -> Option<Vec<u8>> {
        let (_, payload, _) = self.minimap_edit.as_ref()?;
        Some(minimap::raster_of(payload))
    }

    /// Whether the map has unsaved edits of any kind (the panels' word for "dirty").
    fn is_changed(&self) -> bool {
        !self.changed.is_empty()
            || self.changed_tile_cells() > 0
            || self.buildings_changed()
            || self.water_changed()
            || self.climate_changed()
            || !self.placement_chunks.is_empty()
    }

    /// The weather type the scene draws: the preview the panel picked, else the file's own byte.
    pub fn climate_type(&self) -> Option<u8> {
        self.doc.views.settings.as_ref().and_then(|s| s.weather)
    }

    /// The weather byte the file itself carries.
    pub fn source_climate_type(&self) -> Option<u8> {
        self.climate_source
            .as_ref()
            .and_then(|(_, payload, _)| payload.get(1).copied())
    }

    /// Show a climate in the viewport. The type is mirrored into the document's settings view
    /// (the scene reads it), and a save writes the byte when the map's settings chunk can carry
    /// one. Returns whether the pick will be saved; `false` means the map's `0x1F40` payload is
    /// shorter than two bytes (or absent), so the pick is a preview only.
    pub fn preview_climate(&mut self, choice: climate::ClimateChoice) -> bool {
        let byte = match choice {
            climate::ClimateChoice::Map => self.source_climate_type(),
            climate::ClimateChoice::Type(byte) => Some(byte),
        };
        match self.doc.views.settings.as_mut() {
            Some(settings) => settings.weather = byte,
            None => {
                if let Some(byte) = byte {
                    self.doc.views.settings = Some(sf_map::MapSettings {
                        version: 0,
                        settings_format: None,
                        weather: Some(byte),
                        time_of_day_pct: 100,
                    });
                }
            }
        }
        self.climate_payload = match (self.climate_source.as_ref(), choice) {
            (Some((_, payload, _)), climate::ClimateChoice::Type(byte)) if payload.len() >= 2 => {
                climate::payload_with_type(payload, byte).ok()
            }
            _ => None,
        };
        self.climate_source
            .as_ref()
            .is_some_and(|(_, payload, _)| payload.len() >= 2)
    }

    /// Whether the settings chunk differs from the file's.
    pub fn climate_changed(&self) -> bool {
        self.climate_chunk_edit().is_some()
    }

    /// The chunk edit a save owes chunk `0x1F40`.
    fn climate_chunk_edit(&self) -> Option<ChunkEdit> {
        let (from_version, bytes, compressed) = self.climate_source.as_ref()?;
        let payload = self.climate_payload.as_ref()?;
        if bytes == payload {
            return None;
        }
        Some(ChunkEdit::Replace {
            id: u32::from(climate::CHUNK_ID),
            from_version: *from_version,
            version: *from_version,
            payload: payload.clone(),
            compressed: *compressed,
        })
    }

    /// The chunk edit a save owes chunk `0x35` for the regenerated minimap.
    fn minimap_chunk_edit(&self) -> Option<ChunkEdit> {
        let (version, payload, compressed) = self.minimap_edit.as_ref()?;
        if self.minimap_source.is_none() {
            return Some(ChunkEdit::Add {
                id: u32::from(minimap::CHUNK_ID),
                version: *version,
                payload: payload.clone(),
                compressed: *compressed,
            });
        }
        Some(ChunkEdit::Replace {
            id: u32::from(minimap::CHUNK_ID),
            from_version: *version,
            version: *version,
            payload: payload.clone(),
            compressed: *compressed,
        })
    }

    /// The map's name: the source file's stem.
    pub fn name(&self) -> String {
        self.source
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "map".to_string())
    }

    /// The source file's size in bytes.
    #[allow(dead_code)]
    pub fn source_bytes_len(&self) -> usize {
        self.source_bytes.len()
    }

    /// The raw height of a cell, `None` outside the map.
    pub fn height(&self, x: u16, y: u16) -> Option<u16> {
        if x >= self.side || y >= self.side {
            return None;
        }
        self.heights
            .get(usize::from(y) * usize::from(self.side) + usize::from(x))
            .copied()
    }

    /// The whole height field, row-major.
    pub fn heights(&self) -> &[u16] {
        &self.heights
    }

    /// The height field for a brush step. A brush writes through this and then calls
    /// [`OpenMap::set_height`] with the same values, so the change list stays exact; the raw
    /// slice is only for the brush's own read-modify-write of one step.
    pub fn height_field_mut(&mut self) -> &mut [u16] {
        &mut self.heights
    }

    /// Set a cell's height in memory (the brush's write; the file follows on save). Returns the
    /// previous value, `None` outside the map.
    pub fn set_height(&mut self, x: u16, y: u16, height: u16) -> Option<u16> {
        if x >= self.side || y >= self.side {
            return None;
        }
        let at = usize::from(y) * usize::from(self.side) + usize::from(x);
        let slot = self.heights.get_mut(at)?;
        let before = *slot;
        *slot = height;
        if before != height {
            self.mark_height_changed(x, y);
        }
        Some(before)
    }

    /// Note a cell whose height was written through [`OpenMap::height_field_mut`] (the brush's
    /// way), so the save writes it.
    pub fn mark_height_changed(&mut self, x: u16, y: u16) {
        if x < self.side && y < self.side && !self.changed.contains(&(x, y)) {
            self.changed.push((x, y));
        }
    }

    /// How many cells differ from the file on disk.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn changed_cells(&self) -> usize {
        self.changed.len()
    }

    /// Whether the map has edits that are not saved: height cells, tile cells, the starting
    /// buildings or the water levels.
    pub fn is_dirty(&self) -> bool {
        self.is_changed()
    }

    /// The lowest and highest height in the field.
    pub fn height_range(&self) -> (u16, u16) {
        let lo = self.heights.iter().copied().min().unwrap_or(0);
        let hi = self.heights.iter().copied().max().unwrap_or(0);
        (lo, hi)
    }

    /// A one-line summary for the status bar: name, side, chunks, height range, unsaved work.
    pub fn summary(&self) -> String {
        let (lo, hi) = self.height_range();
        // A flat map's range reads "0..=0" — the fact, in the words a map maker uses (looks27):
        // the map is flat, not a range that happens to hold one value.
        let heights = if lo == hi {
            format!("heights flat at {lo}")
        } else {
            format!("heights {lo}..={hi}")
        };
        format!(
            "{}  ·  {}x{} cells  ·  {} blocks  ·  {}  ·  {} height, {} tile, {} \
             building{}, {} water level{}, {} placement{} changed",
            self.name(),
            self.side,
            self.side,
            self.doc.chunks.len(),
            heights,
            self.changed.len(),
            self.changed_tile_cells(),
            if self.buildings_changed() { 1 } else { 0 },
            crate::ui::widgets::plural_suffix(if self.buildings_changed() { 1 } else { 0 }),
            if self.water_changed() { 1 } else { 0 },
            crate::ui::widgets::plural_suffix(if self.water_changed() { 1 } else { 0 }),
            self.placement_chunks.len(),
            crate::ui::widgets::plural_suffix(self.placement_chunks.len())
        )
    }

    /// Write the map, with every changed height cell, tile cell, starting building and water
    /// level, to `path`. The minimap overview (`0x35`) is written only when the panel asked for a
    /// new raster ([`OpenMap::regenerate_minimap`]); after the write that request is spent.
    ///
    /// The writer re-encodes only the chunks the edits touch and copies every other chunk's
    /// stored bytes from the source, so the result differs from the original only inside those
    /// chunks. The destination may not be the source file.
    pub fn save_to(&mut self, path: &Path) -> Result<SaveReport, MapError> {
        if same_file(&self.source, path) {
            return Err(MapError::RefusedSource {
                path: path.to_path_buf(),
            });
        }
        // The minimap is **not** regenerated here: only the panel's button asks for a new raster
        // (`OpenMap::regenerate_minimap`), so a plain edit never replaces the map's own picture.
        let writer = MapWriter::new(&self.doc);
        let mut edits: Vec<MapEdit> = self
            .changed
            .iter()
            .filter_map(|&(x, y)| {
                Some(MapEdit::Height {
                    x,
                    y,
                    height: self.height(x, y)?,
                })
            })
            .collect();
        let height_cells = edits.len();
        let tile_edits = self.tiles.edits_against(&self.source_tiles);
        let tile_cells = tile_edits.len();
        edits.extend(tile_edits);
        let mut chunk_edits: Vec<ChunkEdit> = self.building_chunk_edit().into_iter().collect();
        chunk_edits.extend(self.water_chunk_edit());
        chunk_edits.extend(self.minimap_chunk_edit());
        chunk_edits.extend(self.climate_chunk_edit());
        // The place editor's records (`crate::place`): one edit per placement chunk whose
        // payload its records changed (`0xC`, `0x1D`, `0x1E`, `0x23`, `0x37`).
        chunk_edits.extend(self.placement_chunks.iter().cloned());
        let has = |id: u16| chunk_edits.iter().any(|e| e.id() == u32::from(id));
        let buildings = has(BUILDING_CHUNK);
        let water = has(water::CHUNK_ID);
        let minimap = has(minimap::CHUNK_ID);
        let climate = has(climate::CHUNK_ID);
        let placements = self.placement_chunks.len();
        let (bytes, report) = if edits.is_empty() && chunk_edits.is_empty() {
            let bytes = writer.write_verbatim(&self.source_bytes)?;
            (bytes, WriteReport::default())
        } else {
            writer.write_with_chunks(&self.source_bytes, &edits, &chunk_edits)?
        };
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|source| MapError::Io {
                path: dir.to_path_buf(),
                source,
            })?;
        }
        // A map is the largest file a mod has and the slowest to rebuild by hand: it is written
        // to a temporary file and renamed over the old one (EDAUD-04), so a crash or a full disk
        // during the save leaves the old map whole.
        write_map(path, &bytes).map_err(|source| MapError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        // The button's request is spent: the next save keeps the (now stored) raster.
        self.minimap_edit = None;
        Ok(SaveReport {
            path: path.to_path_buf(),
            bytes: bytes.len(),
            cells: height_cells.saturating_add(tile_cells),
            height_cells,
            tile_cells,
            buildings,
            water,
            minimap,
            climate,
            placements,
            differing_bytes: report.differing_bytes,
            reencoded: report.reencoded.len(),
        })
    }
}

impl From<sf_map::WriteError> for MapError {
    fn from(e: sf_map::WriteError) -> Self {
        MapError::Write(e)
    }
}

/// What a save wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveReport {
    pub path: PathBuf,
    pub bytes: usize,
    /// The number of cells written: height cells plus tile cells.
    pub cells: usize,
    /// The height cells written.
    pub height_cells: usize,
    /// The tile cells written.
    pub tile_cells: usize,
    /// Whether the starting-buildings chunk (`0xB`) was written.
    pub buildings: bool,
    /// Whether the water chunk (`0x28`) was written.
    pub water: bool,
    /// Whether the minimap overview (`0x35`) was regenerated.
    pub minimap: bool,
    /// Whether the map's weather type (`0x1F40`) was written.
    pub climate: bool,
    /// How many placement chunks (`0xC`, `0x1D`, `0x1E`, `0x23`, `0x37`) were written.
    pub placements: usize,
    /// The bytes that differ from the source file.
    pub differing_bytes: usize,
    /// The number of chunks the writer re-encoded (or appended).
    pub reencoded: usize,
}

/// The temporary file a map save writes before renaming it over the destination.
fn temp_path(path: &Path) -> PathBuf {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().map_or_else(
        || "map".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    dir.join(format!(".{name}.{}.ofstage", std::process::id()))
}

/// Write `bytes` to `path` through a temporary file renamed over it: a failed write leaves the
/// old map whole and removes the temporary file (EDAUD-04; the same write `staged` and the
/// script buffer use).
fn write_map(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = temp_path(path);
    let written = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Whether two paths name the same file (compared after canonicalising the parent, since the
/// destination may not exist yet).
fn same_file(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| {
        let parent = p.parent().unwrap_or_else(|| Path::new("."));
        let name = p.file_name().map(|n| n.to_os_string());
        match (parent.canonicalize(), name) {
            (Ok(parent), Some(name)) => Some(parent.join(name)),
            _ => p.canonicalize().ok(),
        }
    };
    match (canon(a), canon(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn corpus_map(name: &str) -> Option<PathBuf> {
        let root = std::env::var_os("SPELLFORCE_CORPUS")?;
        let path = PathBuf::from(root).join("map").join("campaign").join(name);
        path.is_file().then_some(path)
    }

    /// A tiny v3 map: a raw tile layer (4 x 4) and four raw height rows. `buildings` appends a
    /// `0xB` chunk with one version-3 record at (1, 1), type 5; `settings` appends a `0x1F40`
    /// chunk with that payload.
    fn tiny_map(buildings: bool, settings: Option<&[u8]>) -> Vec<u8> {
        let side: u16 = 4;
        let mut tile_payload = Vec::new();
        tile_payload.extend_from_slice(&side.to_le_bytes());
        tile_payload.push(0);
        for i in 0..(side as usize * side as usize) {
            tile_payload.push((i % 3) as u8);
        }
        let mut chunks: Vec<(u32, u16, u16, Vec<u8>)> = vec![(0x2, 0, 6, tile_payload)];
        for row in 0..side {
            let mut p = Vec::new();
            for x in 0..side {
                p.extend_from_slice(&(100 + x).to_le_bytes());
            }
            chunks.push(((u32::from(row) << 16) | 6, 0, 1, p));
        }
        if buildings {
            let mut p = Vec::new();
            for word in [1u16, 1, 0, 0] {
                p.extend_from_slice(&word.to_le_bytes());
            }
            p.extend_from_slice(&[5, 1, 0]);
            chunks.push((0xB, 0, 3, p));
        }
        if let Some(payload) = settings {
            chunks.push((u32::from(climate::CHUNK_ID), 0, 1, payload.to_vec()));
        }
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for (id, flags, version, payload) in chunks {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&payload);
        }
        out
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(tag);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// The brush writes the height field in place; the save must still write those cells (it
    /// once did not, so every brush stroke was lost in the saved map).
    #[test]
    fn a_brush_stroke_reaches_the_saved_map() {
        let dir = temp_dir("openforce-editor-map-brush-save");
        let source = dir.join("tiny.map");
        std::fs::write(&source, tiny_map(false, None)).expect("write");
        let mut editor = crate::terrain::ui::TerrainEditor::new();
        editor.open(&source).expect("the tiny map opens");
        let before = editor
            .map
            .as_ref()
            .and_then(|m| m.height(1, 1))
            .expect("cell");
        editor.brush.radius = 1.0;
        editor.height_step(1, 1, 0.5);
        editor.end_stroke();
        let raised = editor
            .map
            .as_ref()
            .and_then(|m| m.height(1, 1))
            .expect("cell");
        assert!(raised > before, "{before} -> {raised}");
        let out = dir.join("tiny-raised.map");
        editor.save(&out).expect("save");
        let reread = OpenMap::open(&out).expect("the written map opens");
        assert_eq!(reread.height(1, 1), Some(raised));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_map_without_start_buildings_gets_the_chunk_when_one_is_placed() {
        let dir = temp_dir("openforce-editor-map-add-buildings");
        let source = dir.join("tiny.map");
        std::fs::write(&source, tiny_map(false, None)).expect("write");
        let mut map = OpenMap::open(&source).expect("the tiny map opens");
        assert!(map.start_buildings().is_empty());
        assert_eq!(map.building_source(), None);
        assert!(!map.buildings_changed());
        let side = map.side();
        let index = map
            .start_buildings_mut()
            .add(
                crate::terrain::startbuildings::StartBuilding::at(2, 3, 7),
                side,
            )
            .expect("inside the map");
        assert_eq!(index, 0);
        assert!(map.buildings_changed());
        let out = dir.join("tiny-with-buildings.map");
        let report = map.save_to(&out).expect("the added chunk writes");
        assert!(report.buildings);
        let reread = OpenMap::open(&out).expect("the written map opens");
        assert_eq!(reread.start_buildings().len(), 1);
        let added = reread.start_buildings().records()[0];
        assert_eq!((added.x, added.y), (2, 3));
        assert_eq!(reread.building_source().map(|(v, _)| v), Some(3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corpus_map_saves_tiles_buildings_and_a_height_together() {
        let Some(path) = corpus_map("000_Greyfell.map") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let mut map = OpenMap::open(&path).expect("Greyfell opens");
        let table =
            TileTable::from_document(map.document()).expect("Greyfell carries a tile table");
        let (x, y) = (17u16, 23u16);
        let before_tile = map.tiles().get(x, y).expect("inside");
        let tile = (0..=254u8)
            .find(|t| *t != before_tile && table.is_defined(*t))
            .expect("some defined tile differs");
        let brush = PaintBrush { tile, radius: 1.0 };
        let painted = map
            .paint_tiles(&brush, &table, (f32::from(x), f32::from(y)))
            .expect("paints");
        assert!(!painted.is_empty());
        let (hx, hy) = (x + 2, y + 2);
        let before_height = map.height(hx, hy).expect("inside");
        map.set_height(hx, hy, before_height.saturating_add(300));
        let buildings_before = map.start_buildings().len();
        let side = map.side();
        map.start_buildings_mut()
            .add(
                crate::terrain::startbuildings::StartBuilding::at(x, y - 3, 5),
                side,
            )
            .expect("inside");
        assert!(map.is_dirty());
        let dir = temp_dir("openforce-editor-map-three-edits");
        let out = dir.join("greyfell-three-edits.map");
        let report = map.save_to(&out).expect("one save writes all three");
        assert!(report.height_cells >= 1);
        assert!(report.tile_cells >= 1);
        assert!(report.buildings);
        let reread = OpenMap::open(&out).expect("the written map re-reads");
        assert_eq!(reread.height(hx, hy), map.height(hx, hy));
        assert_eq!(reread.tiles().get(x, y), Some(tile));
        assert_eq!(reread.start_buildings().len(), buildings_before + 1);
        assert!(reread
            .start_buildings()
            .records()
            .iter()
            .any(|b| (b.x, b.y) == (x, y - 3) && b.building_type == 5));
        assert!(!reread.is_dirty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corpus_map_opens_with_its_heights_and_saves_elsewhere() {
        let Some(path) = corpus_map("000_Greyfell.map") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let mut map = OpenMap::open(&path).expect("Greyfell opens");
        assert!(map.side() >= 128, "side {}", map.side());
        assert_eq!(
            map.heights().len(),
            usize::from(map.side()) * usize::from(map.side())
        );
        assert!(!map.is_dirty());
        // A save with no edit is the source byte for byte.
        let dir = std::env::temp_dir().join("openforce-editor-map-test");
        let copy = dir.join("greyfell-copy.map");
        let report = map.save_to(&copy).expect("the verbatim save writes");
        assert_eq!(report.differing_bytes, 0);
        assert_eq!(
            std::fs::read(&copy).expect("read back").len(),
            map.source_bytes_len()
        );
        // One edited cell: the file changes, and only in the edited row.
        let (x, y) = (map.side() / 2, map.side() / 2);
        let before = map.height(x, y).expect("inside");
        map.set_height(
            x,
            y,
            before.saturating_add(500).min(crate::terrain::HEIGHT_MAX),
        );
        assert!(map.is_dirty());
        let edited = dir.join("greyfell-edited.map");
        let report = map.save_to(&edited).expect("the edited save writes");
        assert!(report.cells == 1);
        assert!(report.differing_bytes > 0);
        let reread = OpenMap::open(&edited).expect("the written map re-reads");
        assert_eq!(reread.height(x, y), map.height(x, y));
        assert_eq!(reread.side(), map.side());
        // The source is never the destination.
        assert!(matches!(
            map.save_to(&path),
            Err(MapError::RefusedSource { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The first map of the corpus's free-game folder that carries a minimap overview (`0x35`).
    fn overview_map() -> Option<PathBuf> {
        let root = std::env::var_os("SPELLFORCE_CORPUS")?;
        let dir = PathBuf::from(root).join("map").join("lanfreegame");
        let entries = std::fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "map") {
                continue;
            }
            let Ok(doc) = MapDocument::load(&path) else {
                continue;
            };
            if doc
                .chunks_with(minimap::CHUNK_ID)
                .into_iter()
                .next()
                .is_some()
            {
                return Some(path);
            }
        }
        None
    }

    #[test]
    fn a_water_level_edit_saves_and_reopens() {
        let Some(path) = corpus_map("000_Greyfell.map") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let mut map = OpenMap::open(&path).expect("Greyfell opens");
        let before = map
            .water()
            .source(0)
            .expect("Greyfell names a water body")
            .depth;
        assert!(!map.water_changed());
        let changed = map
            .set_water_depth(0, before.saturating_add(25))
            .expect("the body exists");
        assert_eq!(changed, before);
        assert!(map.water_changed());
        assert!(map.is_dirty());
        let dir = temp_dir("openforce-editor-map-water");
        let out = dir.join("greyfell-water.map");
        let report = map.save_to(&out).expect("the water edit saves");
        assert!(report.water, "the 0x28 chunk was written");
        let reread = OpenMap::open(&out).expect("the written map re-reads");
        assert_eq!(
            reread.water().source(0).map(|s| s.depth),
            Some(before.saturating_add(25))
        );
        assert!(!reread.water_changed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_climate_type_edit_saves_and_reopens() {
        // A map whose settings chunk carries a weather byte (four bytes, as the shipped maps'
        // do: format, weather, time of day).
        let dir = temp_dir("openforce-editor-map-climate");
        let source = dir.join("tiny-settings.map");
        std::fs::write(&source, tiny_map(true, Some(&[0, 1, 0x64, 0]))).expect("write");
        let mut map = OpenMap::open(&source).expect("the tiny map opens");
        assert_eq!(map.source_climate_type(), Some(1));
        assert!(map.preview_climate(climate::ClimateChoice::Type(2)));
        assert_eq!(map.climate_type(), Some(2));
        assert!(map.climate_changed());
        let out = dir.join("tiny-storm.map");
        let report = map.save_to(&out).expect("the climate edit saves");
        assert!(report.climate);
        let reread = OpenMap::open(&out).expect("the written map re-reads");
        assert_eq!(reread.source_climate_type(), Some(2));
        // Back to the map's own: the file's byte stands again and nothing is owed.
        assert!(map.preview_climate(climate::ClimateChoice::Map));
        assert_eq!(map.climate_type(), Some(1));
        assert!(!map.climate_changed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_climate_pick_on_a_map_without_a_weather_byte_is_a_preview_only() {
        let Some(path) = corpus_map("000_Greyfell.map") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let mut map = OpenMap::open(&path).expect("Greyfell opens");
        if map.source_climate_type().is_some() {
            eprintln!("Greyfell now carries a weather byte; the preview-only case is untested");
            return;
        }
        // Greyfell's 0x1F40 payload is one byte (format only): no weather byte to write.
        let storable = map.preview_climate(climate::ClimateChoice::Type(2));
        assert!(!storable, "nothing to write");
        assert_eq!(map.climate_type(), Some(2), "the viewport draws the pick");
        assert!(!map.climate_changed());
        let dir = temp_dir("openforce-editor-map-climate-preview");
        let out = dir.join("greyfell-preview.map");
        let report = map
            .save_to(&out)
            .expect("a preview-only pick saves nothing");
        assert!(!report.climate);
        assert_eq!(report.differing_bytes, 0, "the file keeps its own settings");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Where `needle` occurs in `hay`, when it occurs exactly once (a chunk payload in a map).
    fn unique_at(hay: &[u8], needle: &[u8]) -> Option<usize> {
        let mut at = None;
        for (i, window) in hay.windows(needle.len()).enumerate() {
            if window == needle {
                if at.is_some() {
                    return None;
                }
                at = Some(i);
            }
        }
        at
    }

    /// A placed water body: one save writes chunk `0x28` with the new record, the map reloads it,
    /// and every other chunk is the baseline's byte for byte.
    #[test]
    fn a_placed_water_body_saves_and_reloads_with_the_rest_unchanged() {
        let Some(path) = corpus_map("000_Greyfell.map") else {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let dir = temp_dir("openforce-editor-water-place");
        let mut map = OpenMap::open(&path).expect("Greyfell opens");
        let side = map.side();
        let before = map.water().len();
        let (x, y, depth, kind) = (side / 2 + 1, side / 2, 40u16, 0u8);
        // The baseline: the same map saved with no edit at all.
        let baseline = dir.join("baseline.map");
        let report = map.save_to(&baseline).expect("the baseline save writes");
        assert_eq!(report.differing_bytes, 0);
        let index = map
            .add_water_body(x, y, depth, kind)
            .expect("the seed is inside the map");
        assert_eq!(index, before, "a placement appends to the file order");
        assert!(map.water_changed());
        assert!(map.is_dirty());
        let saved = dir.join("placed.map");
        let report = map.save_to(&saved).expect("the placed save writes");
        assert!(report.water, "the save owes chunk 0x28");
        // Reload: the body is there, at the end, and the rest reads back the same.
        let reloaded = OpenMap::open(&saved).expect("the saved map parses");
        assert_eq!(reloaded.water().len(), before + 1);
        let placed = reloaded.water().source(index).expect("the placed body");
        assert_eq!(
            (placed.x, placed.y, placed.depth, placed.kind),
            (x, y, depth, kind)
        );
        assert_eq!(reloaded.side(), side);
        assert_eq!(reloaded.height_range(), map.height_range());
        // Every other chunk is the baseline's: same id, slot, version and payload.
        let a = std::fs::read(&baseline).expect("the baseline reads");
        let b = std::fs::read(&saved).expect("the placed map reads");
        let da = MapDocument::parse(&a).expect("the baseline parses");
        let db = MapDocument::parse(&b).expect("the placed map parses");
        assert_eq!(
            da.chunks.len(),
            db.chunks.len(),
            "no chunk is added or dropped"
        );
        for (ca, cb) in da.chunks.iter().zip(db.chunks.iter()) {
            assert_eq!(
                (ca.id, ca.slot, ca.version),
                (cb.id, cb.slot, cb.version),
                "the chunk order is unchanged"
            );
            if ca.base_id == water::CHUNK_ID {
                continue;
            }
            assert_eq!(ca.payload, cb.payload, "chunk {:#x} is untouched", ca.id);
        }
        // And the bytes: the two files differ only inside chunk 0x28 (a raw-stored chunk in the
        // corpus; a compressed one writes the same payload through zlib).
        let (_, compressed) = reloaded.water_source().expect("the chunk the save wrote");
        let payload_a = da
            .chunks_with(water::CHUNK_ID)
            .into_iter()
            .next()
            .expect("the baseline's chunk")
            .payload
            .clone();
        let payload_b = db
            .chunks_with(water::CHUNK_ID)
            .into_iter()
            .next()
            .expect("the placed chunk")
            .payload
            .clone();
        if !compressed {
            let at_a = unique_at(&a, &payload_a).expect("the baseline payload occurs once");
            let at_b = unique_at(&b, &payload_b).expect("the placed payload occurs once");
            assert_eq!(at_a, at_b, "the chunk sits at the same offset");
            assert_eq!(
                a.get(..at_a),
                b.get(..at_b),
                "everything before is identical"
            );
            let end_a = at_a + payload_a.len();
            let end_b = at_b + payload_b.len();
            assert_eq!(
                a.get(end_a..),
                b.get(end_b..),
                "everything after is identical"
            );
            assert_eq!(
                payload_b.first().copied(),
                payload_a.first().map(|c| c + 1),
                "one more record"
            );
            assert_eq!(
                payload_b.get(1..payload_a.len()),
                payload_a.get(1..),
                "the old records are kept in order"
            );
            let mut record = Vec::new();
            record.extend_from_slice(&x.to_le_bytes());
            record.extend_from_slice(&y.to_le_bytes());
            record.extend_from_slice(&depth.to_le_bytes());
            record.push(kind);
            assert_eq!(
                payload_b.get(payload_a.len()..),
                Some(record.as_slice()),
                "the new record is appended last"
            );
        } else {
            eprintln!("note: the corpus stores 0x28 compressed, the raw check is skipped");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_minimap_overview_is_regenerated_by_a_save_and_a_no_edit_save_keeps_it() {
        let Some(path) = overview_map() else {
            eprintln!("skipped: no corpus map with a 0x35 overview");
            return;
        };
        let mut map = OpenMap::open(&path).expect("the overview map opens");
        let stored = map.stored_minimap().expect("it carries the raster");
        // No edit: the save is the source byte for byte, the stored raster included.
        let dir = temp_dir("openforce-editor-map-minimap");
        let copy = dir.join("copy.map");
        let report = map.save_to(&copy).expect("the verbatim save writes");
        assert!(!report.minimap);
        assert_eq!(report.differing_bytes, 0);
        let reread = OpenMap::open(&copy).expect("the copy re-reads");
        assert_eq!(reread.stored_minimap().as_deref(), Some(stored.as_slice()));
        // One height edit **without** pressing the button: the stored raster is unchanged.
        let (x, y) = (map.side() / 2, map.side() / 2);
        let height = map.height(x, y).expect("inside");
        map.set_height(x, y, height.saturating_add(400));
        let edited = dir.join("edited.map");
        let report = map.save_to(&edited).expect("the edited save writes");
        assert!(!report.minimap, "no button press, no new raster");
        let reread = OpenMap::open(&edited).expect("the edited map re-reads");
        assert_eq!(
            reread.stored_minimap().as_deref(),
            Some(stored.as_slice()),
            "the map's own minimap survives the edit"
        );
        // After the button (the palette rule works without install art), the save writes it.
        let colours = minimap::tile_colours_palette(map.document());
        assert!(map.regenerate_minimap(&colours));
        let regenerated = map.generated_minimap().expect("a raster was built");
        assert_ne!(regenerated, stored);
        let with_raster = dir.join("with-raster.map");
        let report = map.save_to(&with_raster).expect("the button's save writes");
        assert!(report.minimap, "the 0x35 chunk was written");
        let reread = OpenMap::open(&with_raster).expect("the written map re-reads");
        let after = reread.stored_minimap().expect("still carries one");
        assert_eq!(
            after, regenerated,
            "the labels survive, the picture is ours"
        );
        // The request is spent: the next save keeps the raster it just wrote.
        let again = dir.join("again.map");
        let report = map.save_to(&again).expect("a second save writes");
        assert!(!report.minimap, "one press, one write");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A failed write leaves the old map whole: the save goes through a temporary file that is
    /// renamed over the destination, so the destination is never partly written (EDAUD-04).
    #[test]
    fn a_failed_map_write_leaves_the_old_file_whole() {
        let dir = temp_dir("openforce-editor-map-atomic");
        let source = dir.join("tiny.map");
        std::fs::write(&source, tiny_map(false, None)).expect("write");
        let mut map = OpenMap::open(&source).expect("the tiny map opens");
        let out = dir.join("saved.map");
        map.save_to(&out).expect("the first save");
        let before = std::fs::read(&out).expect("read back");
        // An edit whose save must fail: the temporary file's name is taken by a folder.
        let cell = (1u16, 1u16);
        let height = map.height(cell.0, cell.1).expect("inside");
        map.set_height(cell.0, cell.1, height.saturating_add(100));
        let blocker = temp_path(&out);
        std::fs::create_dir_all(&blocker).expect("the blocker");
        assert!(map.save_to(&out).is_err(), "the write cannot start");
        assert_eq!(
            std::fs::read(&out).expect("still there"),
            before,
            "the old map is untouched by the failed save"
        );
        assert!(map.is_dirty(), "the edit still waits");
        std::fs::remove_dir_all(&blocker).expect("unblock");
        map.save_to(&out).expect("the save works again");
        let reread = OpenMap::open(&out).expect("the written map opens");
        assert_eq!(reread.height(cell.0, cell.1), map.height(cell.0, cell.1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_file_is_an_error_not_a_panic() {
        let dir = std::env::temp_dir().join("openforce-editor-map-bad");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("bad.map");
        std::fs::write(&path, b"not a map").expect("write");
        assert!(OpenMap::open(&path).is_err());
        assert!(OpenMap::open(&dir.join("missing.map")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A flat map's summary says the map is flat, not that its heights are a one-value range
    /// ("heights 0..=0", looks27's editor item).
    #[test]
    fn a_flat_maps_summary_says_flat() {
        let mut map = OpenMap::from_bytes(Path::new("tiny.map"), tiny_map(false, None))
            .expect("the map opens");
        for height in map.height_field_mut() {
            *height = 100;
        }
        let summary = map.summary();
        assert!(summary.contains("heights flat at 100"), "{summary}");
        assert!(!summary.contains("100..=100"), "{summary}");
        // A map with a real range keeps the range.
        let ranged = OpenMap::from_bytes(Path::new("tiny.map"), tiny_map(false, None))
            .expect("the map opens");
        let summary = ranged.summary();
        assert!(summary.contains("heights 100..=103"), "{summary}");
    }
}
