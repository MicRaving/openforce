// SPDX-License-Identifier: GPL-3.0-or-later
//! Placing the map's entities: buildings, units, objects, monuments, portals and start points.
//!
//! # What this module owns
//!
//! * [`PlaceState`] — the map's placement records, edited as records (select, place, move,
//!   delete, rotate, duplicate) with one undo history, and the chunk edits a save owes.
//! * [`Selection`] — which record the left bar and the viewport are about.
//! * `palette` — the right bar's buildings, units and objects grids (the shared catalogue's icon
//!   grid, `crate::catalog`, plus the start-point marker and the loader's refusal list).
//! * `details` — the left bar's instance details.
//! * `scene` — the viewport's placed figures, start-point markers, selection ring and ghost.
//!
//! # The records
//!
//! The map's placement chunks are chunk `0xB` (starting buildings, edited by [`crate::terrain::
//! startbuildings`]), `0xC` (units), `0x1D` (world objects), `0x1E` (monuments and the bindstone),
//! `0x23` (portals) and `0x37` (start points). This module edits `0xC`/`0x1D`/`0x1E`/`0x23`/`0x37`
//! through `sf_map::project`'s record types — the same decode the native project format uses, so
//! the records are lossless and a save writes back only the chunks that changed. Buildings stay
//! with [`crate::terrain::startbuildings::StartBuildingList`]: it is the list the terrain editor's
//! own panel already edits, and one list must have one owner.
//!
//! # Rotation and size (MAP-01-P1)
//!
//! Every family but the start points stores a **whole-degree angle** in a field the engine's own
//! loader reads as the entity's heading: `0xB` +4, `0xC` +4, `0x1D` +6, `0x1E` +6, `0x23` +4.
//! **No placement chunk stores a size**: a figure's size is its creature row's `Scaling`, an
//! object's its type's own scale. [`Rotation`] therefore reports `size: false` everywhere and the
//! panel's Shift+wheel says so instead of inventing a field.
//!
//! # Saving
//!
//! [`PlaceState::sync`] hands the map the chunk edits the records now owe
//! ([`crate::terrain::map::OpenMap::set_placement_chunks`]); the map's one save writes them beside
//! the height, tile, water and starting-building edits. Nothing is written by a panel draw.

use std::collections::{BTreeMap, BTreeSet};

use sf_map::project::{
    self, EntityChunk, EntityRecords, Monument, Portal, StartPointRecord, Unit, WorldObject,
};
use sf_map::{ChunkEdit, MapDocument};

use crate::terrain::map::OpenMap;
use crate::terrain::startbuildings::StartBuildingList;

pub mod blocking;
mod group;
mod story;
pub mod valid;

/// One family of placement records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Family {
    /// Chunk `0xB`: a starting building (owned by the terrain editor's own list).
    Building,
    /// Chunk `0xC`: a placed unit (a figure).
    Unit,
    /// Chunk `0x1D`: a world object (a tree, a rock, a chest, a corpse…).
    Object,
    /// Chunk `0x1E`: a monument or the bindstone.
    Monument,
    /// Chunk `0x23`: a portal.
    Portal,
    /// Chunk `0x37`: a start point.
    StartPoint,
}

impl Family {
    /// Every family, in the order the panels list them.
    pub const ALL: [Family; 6] = [
        Family::Building,
        Family::Unit,
        Family::Object,
        Family::Monument,
        Family::Portal,
        Family::StartPoint,
    ];

    /// The word the panels use.
    pub fn label(self) -> &'static str {
        match self {
            Family::Building => "Building",
            Family::Unit => "Unit",
            Family::Object => "Object",
            Family::Monument => "Monument",
            Family::Portal => "Portal",
            Family::StartPoint => "Start point",
        }
    }

    /// The plural, for a count.
    pub fn plural(self) -> &'static str {
        match self {
            Family::Building => "buildings",
            Family::Unit => "units",
            Family::Object => "objects",
            Family::Monument => "monuments",
            Family::Portal => "portals",
            Family::StartPoint => "start points",
        }
    }

    /// The chunk the family lives in; `None` for the starting buildings, whose chunk the
    /// terrain editor's list owns.
    pub fn chunk_id(self) -> Option<u16> {
        match self {
            Family::Building => None,
            Family::Unit => Some(0xC),
            Family::Object => Some(0x1D),
            Family::Monument => Some(0x1E),
            Family::Portal => Some(0x23),
            Family::StartPoint => Some(0x37),
        }
    }

    /// Whether the family's record has an angle field (MAP-01-P1).
    pub fn stores_rotation(self) -> bool {
        !matches!(self, Family::StartPoint)
    }

    /// Whether the family's record has a size field. No placement record does (MAP-01-P1).
    pub fn stores_size(self) -> bool {
        false
    }

    /// The record's angle field name, for a tooltip; `None` without one.
    pub fn angle_field(self) -> Option<&'static str> {
        match self {
            Family::Building => Some("angle (+4)"),
            Family::Unit => Some("angle (+4)"),
            Family::Object => Some("angle (+6, `pos`)"),
            Family::Monument => Some("angle (+6)"),
            Family::Portal => Some("angle (+4)"),
            Family::StartPoint => None,
        }
    }
}

/// One record, by family and index in that family's file order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Selection {
    /// Nothing is selected.
    #[default]
    None,
    Building(usize),
    Unit(usize),
    Object(usize),
    Monument(usize),
    Portal(usize),
    StartPoint(usize),
}

impl Selection {
    /// The family the selection names.
    pub fn family(self) -> Option<Family> {
        match self {
            Selection::None => None,
            Selection::Building(_) => Some(Family::Building),
            Selection::Unit(_) => Some(Family::Unit),
            Selection::Object(_) => Some(Family::Object),
            Selection::Monument(_) => Some(Family::Monument),
            Selection::Portal(_) => Some(Family::Portal),
            Selection::StartPoint(_) => Some(Family::StartPoint),
        }
    }

    /// The record's index in its family.
    pub fn index(self) -> Option<usize> {
        match self {
            Selection::None => None,
            Selection::Building(i)
            | Selection::Unit(i)
            | Selection::Object(i)
            | Selection::Monument(i)
            | Selection::Portal(i)
            | Selection::StartPoint(i) => Some(i),
        }
    }

    /// A selection of `family` at `index`.
    pub fn at(family: Family, index: usize) -> Selection {
        match family {
            Family::Building => Selection::Building(index),
            Family::Unit => Selection::Unit(index),
            Family::Object => Selection::Object(index),
            Family::Monument => Selection::Monument(index),
            Family::Portal => Selection::Portal(index),
            Family::StartPoint => Selection::StartPoint(index),
        }
    }
}

/// What the palette holds: the family whose record a ground click places, the table row it names,
/// the human word for it and the angle it is placed at (Ctrl+wheel turns it before placement).
/// `id` is a chunk-2029 `BuildingID`, a chunk-2024 `UnitID` or a chunk-2050 `ObjectID`;
/// [`Family::StartPoint`] ignores it and places an unnamed marker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    /// The family to place.
    pub family: Family,
    /// The table row (a building, unit or object id).
    pub id: u16,
    /// The word the palette showed, for the status line and the ghost's label.
    pub name: String,
    /// The whole-degree angle the record is placed at (only a family with an angle field).
    pub angle: u16,
}

impl Pick {
    /// A pick of one catalogue row, placed at angle 0.
    pub fn new(family: Family, id: u16, name: impl Into<String>) -> Pick {
        Pick {
            family,
            id,
            name: name.into(),
            angle: 0,
        }
    }

    /// A pick placed at an angle.
    pub fn with_angle(family: Family, id: u16, name: impl Into<String>, angle: u16) -> Pick {
        Pick {
            family,
            id,
            name: name.into(),
            angle: angle % 360,
        }
    }
}

/// Whether a family can rotate and size the selected record, and which field it writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rotation {
    /// Whether the record stores an angle.
    pub rotation: bool,
    /// Whether the record stores a size. False for every family (MAP-01-P1).
    pub size: bool,
}

impl Rotation {
    /// The rule of one family.
    pub fn of(family: Family) -> Rotation {
        Rotation {
            rotation: family.stores_rotation(),
            size: family.stores_size(),
        }
    }
}

/// One copied placement: its record as it stands and its cell offset from the copy's origin
/// (the set's smallest cell), so a paste keeps the copied set's relative layout (EDAUD-48).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipRecord {
    pub family: Family,
    /// The cell offset from the copy's origin; the paste target plus this is the record's cell.
    pub dx: i32,
    pub dy: i32,
    pub record: ClipData,
}

/// A placement record of any family, as copied (EDAUD-48). The records are `Copy`, so the
/// clipboard keeps them whole - every field a paste writes back, not a summary of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipData {
    Building(crate::terrain::startbuildings::StartBuilding),
    Unit(Unit),
    Object(WorldObject),
    Monument(Monument),
    Portal(Portal),
    StartPoint(StartPointRecord),
}

impl ClipData {
    /// The record's cell, as its family stores it.
    fn cell(&self) -> (u16, u16) {
        match self {
            ClipData::Building(b) => (b.x, b.y),
            ClipData::Unit(r) => (r.x, r.y),
            ClipData::Object(r) => (r.x, r.y),
            ClipData::Monument(r) => (r.x, r.y),
            ClipData::Portal(r) => (r.x, r.y),
            ClipData::StartPoint(r) => (r.word0, r.word2),
        }
    }
}

/// The chunk metadata one family's records came from: what a save has to match to know whether
/// the records changed, and the descriptor a re-encoded chunk is written with.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ChunkMeta {
    /// The descriptor's id word (`(slot << 16) | base id`).
    id: u32,
    /// The chunk version (it selects the record size and the optional fields).
    version: u16,
    /// The descriptor's flags (bit 0: stored zlib-compressed).
    flags: u16,
    /// The inflated size the source descriptor declared.
    decompressed_size: u32,
    /// The payload the source chunk held (empty when the map carried none).
    source: Vec<u8>,
    /// Whether the map itself carried the chunk (false: a save must add it).
    present: bool,
}

impl ChunkMeta {
    /// The metadata of a chunk the map carries.
    fn of_chunk(chunk: &EntityChunk, source: Vec<u8>) -> ChunkMeta {
        ChunkMeta {
            id: chunk.id,
            version: chunk.version,
            flags: chunk.flags,
            decompressed_size: chunk.decompressed_size,
            source,
            present: true,
        }
    }

    /// The metadata of a chunk a save would add: the family's base id in slot 0, at `version`,
    /// stored compressed like every chunk of every shipped map.
    fn absent(chunk_id: u16, version: u16) -> ChunkMeta {
        ChunkMeta {
            id: u32::from(chunk_id),
            version,
            flags: 1,
            decompressed_size: 0,
            source: Vec::new(),
            present: false,
        }
    }

    /// The chunk version a family's first records are written at when the map carries none: the
    /// newest version each reader models, so a new record's every field is storable.
    fn default_version(chunk_id: u16) -> u16 {
        match chunk_id {
            0xC => 5,
            0x1D => 6,
            _ => 1,
        }
    }
}

/// One family's records and the chunk they came from.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Store {
    /// The chunk's metadata; `None` when the map's chunk could not be decoded losslessly and
    /// therefore travels verbatim (the family is read-only then).
    meta: Option<ChunkMeta>,
    /// Why the family is read-only, when it is.
    note: Option<String>,
}

impl Store {
    /// The store of a family the map does not carry at all (editable, the chunk is added).
    fn absent(family: Family) -> Store {
        let chunk_id = family.chunk_id().unwrap_or(0);
        Store {
            meta: Some(ChunkMeta::absent(
                chunk_id,
                ChunkMeta::default_version(chunk_id),
            )),
            note: None,
        }
    }

    /// Whether a click may edit this family.
    fn editable(&self) -> bool {
        self.meta.is_some()
    }
}

/// The map's placement records, the selection, the held pick and one undo history.
pub struct PlaceState {
    /// Chunk `0xC`.
    units: Vec<Unit>,
    /// Chunk `0x1D`.
    objects: Vec<WorldObject>,
    /// Chunk `0x1E`.
    monuments: Vec<Monument>,
    /// Chunk `0x23`.
    portals: Vec<Portal>,
    /// Chunk `0x37`.
    start_points: Vec<StartPointRecord>,
    /// The chunk metadata of each non-building family, in the order of `FAMILY_STORES`.
    stores: Vec<(Family, Store)>,
    /// Whether the records were read from a map already.
    loaded: bool,
    /// The record the left bar and the viewport are about (the primary of a group).
    pub selection: Selection,
    /// The other records of a multi-selection (Shift+click, a box): moved and deleted with the
    /// primary. Never holds the primary itself; cleared by every structural edit.
    pub group: Vec<Selection>,
    /// The selector's box drag: the cell and the screen point the press started at.
    pub(crate) box_from: Option<((u16, u16), egui::Pos2)>,
    /// The cell a group drag last moved from.
    pub(crate) drag_cell: Option<(u16, u16)>,
    /// The engine's passability of the current tiles (MAP-01-08), keyed by a hash of the tile
    /// layer: the placement verdict reads it ([`valid`]).
    passability: Option<(u64, crate::terrain::passability::PassabilityGrid)>,
    /// The building and object footprints of the database (MAP-01-07), read once.
    footprints: Option<sf_game::footprint::FootprintCatalog>,
    /// The last verdict for the held pick at the hover cell, for the ghost and the cursor label.
    pub verdict: valid::Verdict,
    /// The types picked most recently, newest first, per family (the palette's "Recently used").
    pub recent: Vec<(Family, u16)>,
    /// The types the author starred, in the order they starred them (the palette's "Favourites").
    /// Kept across a map re-read like the recent list; not written to the settings file yet (an
    /// open point of UX-15).
    pub favourites: Vec<(Family, u16)>,
    /// Whether the held type came from dragging a palette tile (UX-15): only then does releasing
    /// the button over the map place it. A click arms nothing, so a click's own release never
    /// places a second record.
    pub drag: bool,
    /// Instance variants (EDITOR-PLACE-02) were changed since the last save: the save writes the
    /// mod's overlay files of their chunks.
    pub variants_dirty: bool,
    /// The variants made since the map opened: a save drops the ones no placement names.
    pub(crate) created_variants: BTreeSet<u16>,
    /// Whether the mod's variant rows were read into the data document for this map.
    pub(crate) variants_adopted: bool,
    /// A variant unit id -> its base type: the viewport draws the base's model and the panels
    /// its name.
    pub art_alias: BTreeMap<u16, u16>,
    /// Kitbashing (EDITOR-PLACE-06): a building may overlap another building's footprint or a
    /// unit's cell. Off keeps the EDITOR-PLACE-03 checks; on only lifts those overlap checks (the
    /// ground and rim checks, and the engine's one-object-per-anchor-cell rule, stay).
    pub allow_overlap: bool,
    /// Draw the merged blocking footprint of the placements around the cursor or the selection.
    pub show_blocking: bool,
    /// The merged blocking cells of the placements near the focus: `(key, cell -> records)`.
    pub(crate) blocking_cache: Option<(u64, blocking::Cells)>,
    /// What a ground click places (`None`: a click selects).
    pub held: Option<Pick>,
    /// The copied placements (EDAUD-48): Ctrl+C copies the selection with its group, Ctrl+V
    /// pastes them at the cursor. It survives a map change - a camp copied from one map is
    /// exactly what a paste into the next one is for.
    pub clipboard: Vec<ClipRecord>,
    /// Armed by the campaign's pickers (EDAUD-23): the next click on the map delivers its cell
    /// ([`PlaceState::take_picked_cell`]) instead of placing or selecting.
    pub cell_pick: bool,
    /// The cell a pick delivered; taken once by the shell.
    pub(crate) picked_cell: Option<(u16, u16)>,
    /// The name typed for the next start point.
    pub new_start_name: String,
    /// Which placement category the right bar has open (one at a time: the shared catalogue's
    /// state carries one kind's grid, filter and icon queue).
    pub open_category: Option<Family>,
    /// The last operation's line for the status bar.
    pub status: Option<String>,
    /// The note the last placement's record set (a text row it created), for the status line.
    pending_note: Option<String>,
    /// The families whose records changed since [`PlaceState::sync`] last ran: an edit marks only
    /// what it touched, so a dragged unit does not re-encode the map's five thousand objects.
    pending: BTreeSet<Family>,
    /// The install's database (the catalogue's source, the race names, the text rows); `None`
    /// until [`super::state`] reads it.
    pub database: Option<sf_data::Database>,
    /// The shared catalogue read from [`PlaceState::database`] (names, race words).
    pub catalog: Option<crate::catalog::Catalog>,
    /// The install the database came from (the text writer's `GameData.cff`).
    install: Option<std::path::PathBuf>,
    /// The project's mod folder (where a new text row is written).
    mod_dir: Option<std::path::PathBuf>,
    /// Chunk 2016's English rows by text id, and the reverse for an exact name.
    texts: std::collections::BTreeMap<u16, String>,
    text_ids: std::collections::HashMap<String, u16>,
    /// The game's race names by race byte (chunk 2022 `StringID` through chunk 2016).
    race_names: BTreeMap<u8, String>,
    /// A "Focus" click's cell, for the shell to move the camera to (taken by the caller).
    pub focus_request: Option<(u16, u16)>,
    /// The Story character NPC field takes the keyboard focus on this frame: the Campaign tab's
    /// link-unit button asked for it (EDAUD-22).
    pub focus_story: bool,
    /// Cells whose ground height changed since the world objects were last laid on it: the shell
    /// draws the objects near them again when the stroke is over
    /// ([`crate::place::scene::reground`]), so a placed object and its decal follow the ground.
    pub reground_cells: std::collections::BTreeSet<(u16, u16)>,
    /// The cell under the cursor in the viewport (the ghost's spot).
    pub hover: Option<(u16, u16)>,
    /// A scripted `place:hover` cell: the shell uses it while no real pointer is over the
    /// viewport, so a capture's hover survives the terrain hover being empty.
    pub scripted_hover: Option<(u16, u16)>,
    /// The unit models, , kept across scene builds ([`super::art::FigureCache`]).
    pub figures: super::art::FigureCache,
    /// Where this module's nodes are in the built scene ([`super::scene::Handles`]).
    pub(crate) handles: super::scene::Handles,
    /// The node transforms the renderer was last handed.
    pub(crate) applied: Vec<sf_render::Mat4>,
    /// How many structural edits (place, delete, duplicate, undo) were made: the shell rebuilds
    /// the scene when it changes, and never for a move or a rotation.
    epoch: u64,
    /// A drag of the selected record is in progress (the pointer went down on it).
    pub(crate) dragging: bool,
    history: Vec<Snapshot>,
    future: Vec<Snapshot>,
    /// The project-wide History's hook (UX-06): one named step per committed placement edit,
    /// drained by the shell ([`crate::ui::history`]).
    pub steps: crate::ui::history::Hook,
}

/// The families whose records this module owns, in the order `stores` lists them.
const OWNED_FAMILIES: [Family; 5] = [
    Family::Unit,
    Family::Object,
    Family::Monument,
    Family::Portal,
    Family::StartPoint,
];

/// The whole editable state of the placement records, for undo.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    units: Vec<Unit>,
    objects: Vec<WorldObject>,
    monuments: Vec<Monument>,
    portals: Vec<Portal>,
    start_points: Vec<StartPointRecord>,
    buildings: StartBuildingList,
    selection: Selection,
}

impl Default for PlaceState {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaceState {
    /// The empty state: no map read yet.
    pub fn new() -> PlaceState {
        PlaceState {
            units: Vec::new(),
            objects: Vec::new(),
            monuments: Vec::new(),
            portals: Vec::new(),
            start_points: Vec::new(),
            stores: OWNED_FAMILIES
                .iter()
                .map(|f| (*f, Store::absent(*f)))
                .collect(),
            loaded: false,
            selection: Selection::None,
            group: Vec::new(),
            box_from: None,
            drag_cell: None,
            passability: None,
            footprints: None,
            verdict: valid::Verdict::Ok,
            recent: Vec::new(),
            favourites: Vec::new(),
            drag: false,
            variants_dirty: false,
            created_variants: BTreeSet::new(),
            variants_adopted: false,
            art_alias: BTreeMap::new(),
            allow_overlap: false,
            show_blocking: false,
            blocking_cache: None,
            held: None,
            clipboard: Vec::new(),
            cell_pick: false,
            picked_cell: None,
            new_start_name: String::new(),
            open_category: Some(Family::Building),
            status: None,
            pending_note: None,
            pending: BTreeSet::new(),
            database: None,
            catalog: None,
            install: None,
            mod_dir: None,
            texts: BTreeMap::new(),
            text_ids: std::collections::HashMap::new(),
            race_names: BTreeMap::new(),
            focus_request: None,
            focus_story: false,
            reground_cells: std::collections::BTreeSet::new(),
            hover: None,
            scripted_hover: None,
            figures: super::art::FigureCache::default(),
            handles: super::scene::Handles::default(),
            applied: Vec::new(),
            epoch: 0,
            dragging: false,
            history: Vec::new(),
            future: Vec::new(),
            steps: crate::ui::history::Hook::new(),
        }
    }

    /// Read the placement records of an open map. Called when a map opens (a re-read drops the
    /// history, as the records it named are gone); the loaded database is kept.
    pub fn load(&mut self, map: &OpenMap) {
        // The database, the catalogue, the text index and the two folders outlive a re-read: a
        // new map only replaces the records and the history.
        let kept = (
            self.database.take(),
            self.catalog.take(),
            self.install.take(),
            self.mod_dir.take(),
            std::mem::take(&mut self.texts),
            std::mem::take(&mut self.text_ids),
            std::mem::take(&mut self.race_names),
        );
        let footprints = self.footprints.take();
        let recent = std::mem::take(&mut self.recent);
        let favourites = std::mem::take(&mut self.favourites);
        let (allow_overlap, show_blocking) = (self.allow_overlap, self.show_blocking);
        *self = PlaceState::new();
        self.footprints = footprints;
        self.recent = recent;
        self.favourites = favourites;
        self.allow_overlap = allow_overlap;
        self.show_blocking = show_blocking;
        self.database = kept.0;
        self.catalog = kept.1;
        self.install = kept.2;
        self.mod_dir = kept.3;
        self.texts = kept.4;
        self.text_ids = kept.5;
        self.race_names = kept.6;
        self.loaded = true;
        let project = match project::split(map.document(), map.source_bytes()) {
            Ok(project) => project,
            Err(e) => {
                self.status = Some(format!(
                    "the placement records cannot be read (the map's data does not split): {e}"
                ));
                for (_, store) in &mut self.stores {
                    *store = Store {
                        meta: None,
                        note: Some("the map's placement data cannot be read".to_string()),
                    };
                }
                return;
            }
        };
        for chunk in project.entities.chunks {
            let family = match &chunk.body {
                EntityRecords::Units(_) => Family::Unit,
                EntityRecords::WorldObjects(_) => Family::Object,
                EntityRecords::Monuments(_) => Family::Monument,
                EntityRecords::Portals(_) => Family::Portal,
                EntityRecords::StartPoints(_) => Family::StartPoint,
                // The starting buildings have their own list and their own chunk reader; the
                // clan list is not a placement this editor makes.
                EntityRecords::StartingBuildings(_)
                | EntityRecords::Regions(_)
                | EntityRecords::Clans(_) => continue,
            };
            let source = map
                .document()
                .chunks_with(chunk.base_id())
                .into_iter()
                .find(|c| c.version == chunk.version)
                .map(|c| c.payload.clone())
                .unwrap_or_default();
            let meta = ChunkMeta::of_chunk(&chunk, source);
            match chunk.body {
                EntityRecords::Units(records) => self.units = records,
                EntityRecords::WorldObjects(records) => self.objects = records,
                EntityRecords::Monuments(records) => self.monuments = records,
                EntityRecords::Portals(records) => self.portals = records,
                EntityRecords::StartPoints(records) => self.start_points = records,
                _ => {}
            }
            if let Some((_, store)) = self.stores.iter_mut().find(|(f, _)| *f == family) {
                *store = Store {
                    meta: Some(meta),
                    note: None,
                };
            }
        }
        // A placement chunk the project carried verbatim is not decoded: its records would be
        // overwritten by a re-encoding, so the family stays read-only.
        for note in &project.entities.verbatim_placements {
            let base = u16::try_from(note.id & 0xFFFF).unwrap_or(0);
            let family = OWNED_FAMILIES
                .iter()
                .copied()
                .find(|f| f.chunk_id() == Some(base));
            if let Some(family) = family {
                if let Some((_, store)) = self.stores.iter_mut().find(|(f, _)| *f == family) {
                    if store.meta.is_some() {
                        *store = Store {
                            meta: None,
                            note: Some(format!(
                                "part of this map (block 0x{base:02X}) could not be decoded \
                                 losslessly ({}); it is kept as it is",
                                note.reason
                            )),
                        };
                    }
                }
            }
        }
        let counts = format!(
            "{} units, {} objects, {} monuments, {} portals, {} start points",
            self.units.len(),
            self.objects.len(),
            self.monuments.len(),
            self.portals.len(),
            self.start_points.len()
        );
        self.status = Some(format!("placement records read: {counts}"));
    }

    /// Whether the records were read from a map.
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// How many records a family holds.
    pub fn count(&self, family: Family) -> usize {
        match family {
            Family::Building => 0,
            Family::Unit => self.units.len(),
            Family::Object => self.objects.len(),
            Family::Monument => self.monuments.len(),
            Family::Portal => self.portals.len(),
            Family::StartPoint => self.start_points.len(),
        }
    }

    /// Why a family cannot be edited, when it cannot (a chunk that did not decode).
    pub fn family_note(&self, family: Family) -> Option<&str> {
        self.stores
            .iter()
            .find(|(f, _)| *f == family)
            .and_then(|(_, store)| store.note.as_deref())
    }

    /// The cell a picker's click delivered; taken once (EDAUD-23).
    pub fn take_picked_cell(&mut self) -> Option<(u16, u16)> {
        self.picked_cell.take()
    }

    /// The cell of a record, `None` for no selection or an index past the family. The open map is
    /// a parameter because the starting buildings live on it.
    pub fn cell_of(&self, map: &OpenMap, selection: Selection) -> Option<(u16, u16)> {
        match selection {
            Selection::None => None,
            Selection::Building(i) => map.start_buildings().records().get(i).map(|b| (b.x, b.y)),
            Selection::Unit(i) => self.units.get(i).map(|r| (r.x, r.y)),
            Selection::Object(i) => self.objects.get(i).map(|r| (r.x, r.y)),
            Selection::Monument(i) => self.monuments.get(i).map(|r| (r.x, r.y)),
            Selection::Portal(i) => self.portals.get(i).map(|r| (r.x, r.y)),
            Selection::StartPoint(i) => self.start_points.get(i).map(|r| (r.word0, r.word2)),
        }
    }

    /// The angle of a record in whole degrees, `None` when the family has no angle.
    pub fn angle_of(&self, map: &OpenMap, selection: Selection) -> Option<u16> {
        match selection {
            Selection::None => None,
            Selection::Building(i) => map.start_buildings().records().get(i).map(|b| b.angle),
            Selection::Unit(i) => self.units.get(i).map(|r| r.word4),
            Selection::Object(i) => self.objects.get(i).map(|r| r.pos),
            Selection::Monument(i) => self.monuments.get(i).map(|r| r.word6),
            Selection::Portal(i) => self.portals.get(i).map(|r| r.word4),
            Selection::StartPoint(_) => None,
        }
    }

    /// The table row a record names (a building, unit or object id); `None` for the families
    /// whose record has no catalogue key.
    pub fn kind_of(&self, map: &OpenMap, selection: Selection) -> Option<u16> {
        match selection {
            Selection::None => None,
            Selection::Building(i) => map
                .start_buildings()
                .records()
                .get(i)
                .map(|b| u16::from(b.building_type)),
            Selection::Unit(i) => self.units.get(i).map(|r| r.unit),
            Selection::Object(i) => self.objects.get(i).map(|r| r.object),
            Selection::Monument(i) => self.monuments.get(i).map(|r| r.object),
            Selection::Portal(_) | Selection::StartPoint(_) => None,
        }
    }

    /// The start point's name text id (`0` when unnamed).
    pub fn start_name_id(&self, index: usize) -> Option<u32> {
        self.start_points.get(index).map(|r| r.dword4)
    }

    /// The owner/clan byte a record carries, when it carries one (a unit's `+12`).
    pub fn owner_of(&self, selection: Selection) -> Option<u8> {
        match selection {
            Selection::Unit(i) => self.units.get(i).map(|r| r.owner_clan),
            _ => None,
        }
    }

    /// A unit's two neutral record words (`+8`'s low word, `+10`) and its `+13` byte — shown, not
    /// interpreted (MAP-01-P1).
    pub fn unit_neutral_words(&self, selection: Selection) -> (u16, u16, u8) {
        match selection {
            Selection::Unit(i) => self
                .units
                .get(i)
                .map(|r| (r.word8, r.word10, r.byte13.unwrap_or(0)))
                .unwrap_or((0, 0, 0)),
            _ => (0, 0, 0),
        }
    }

    /// The table keys a family's records name, for the palette's "placed on this map" filter.
    pub fn placed_ids(&self, family: Family) -> BTreeSet<u16> {
        match family {
            Family::Building => BTreeSet::new(),
            Family::Unit => self.units.iter().map(|r| r.unit).collect(),
            Family::Object => self.objects.iter().map(|r| r.object).collect(),
            Family::Monument => self.monuments.iter().map(|r| r.object).collect(),
            Family::Portal | Family::StartPoint => BTreeSet::new(),
        }
    }

    /// Set the selected record's angle (the details panel's field).
    pub fn set_selected_angle(&mut self, map: &mut OpenMap, angle: u16) -> bool {
        let selection = self.selection;
        let Some(current) = self.angle_of(map, selection) else {
            return false;
        };
        let delta = i32::from(angle) - i32::from(current);
        if delta == 0 {
            return false;
        }
        self.rotate_selected(map, delta)
    }

    /// Set the selected starting building's owner (0 is neutral), the left bar's field.
    ///
    /// A building's owner is a word of its `0xB` record; the list lives on the map
    /// ([`OpenMap::start_buildings_mut`]) and a save writes it whole, so the edit goes there and
    /// the placement history takes the snapshot.
    pub fn set_selected_owner(&mut self, map: &mut OpenMap, owner: u16) -> bool {
        let Selection::Building(index) = self.selection else {
            return false;
        };
        if map
            .start_buildings()
            .records()
            .get(index)
            .is_none_or(|record| record.owner == owner)
        {
            return false;
        }
        let changed = self.edit(map, |_state, map| {
            map.start_buildings_mut().set_owner(index, owner).is_ok()
        });
        if changed {
            self.epoch = self.epoch.saturating_add(1);
            self.pending.insert(Family::Building);
            self.status = Some(format!("building {index}: owner set to {owner}"));
            self.note_step(format!("building {index}: owner {owner}"));
            self.sync(map);
        }
        changed
    }

    /// Set the selected starting building's level (the left bar's field); the record's `level`
    /// byte is what the game's start builds the building at.
    pub fn set_selected_level(&mut self, map: &mut OpenMap, level: u8) -> bool {
        let Selection::Building(index) = self.selection else {
            return false;
        };
        if map
            .start_buildings()
            .records()
            .get(index)
            .is_none_or(|record| record.level == level)
        {
            return false;
        }
        let changed = self.edit(map, |_state, map| {
            map.start_buildings_mut().set_level(index, level).is_ok()
        });
        if changed {
            self.epoch = self.epoch.saturating_add(1);
            self.pending.insert(Family::Building);
            self.status = Some(format!("building {index}: level set to {level}"));
            self.note_step(format!("building {index}: level {level}"));
            self.sync(map);
        }
        changed
    }

    /// Take the current records and the map's building list, for an undo step.
    fn snapshot(&self, map: &OpenMap) -> Snapshot {
        Snapshot {
            units: self.units.clone(),
            objects: self.objects.clone(),
            monuments: self.monuments.clone(),
            portals: self.portals.clone(),
            start_points: self.start_points.clone(),
            buildings: map.start_buildings().clone(),
            selection: self.selection,
        }
    }

    /// Put a snapshot back, list and all.
    fn restore(&mut self, map: &mut OpenMap, snapshot: Snapshot) {
        self.units = snapshot.units;
        self.objects = snapshot.objects;
        self.monuments = snapshot.monuments;
        self.portals = snapshot.portals;
        self.start_points = snapshot.start_points;
        *map.start_buildings_mut() = snapshot.buildings;
        self.selection = snapshot.selection;
        self.group.clear();
    }

    /// Run an edit: snapshot first, then the change; `false` when the change was refused (the
    /// snapshot is then dropped).
    fn edit<F>(&mut self, map: &mut OpenMap, change: F) -> bool
    where
        F: FnOnce(&mut PlaceState, &mut OpenMap) -> bool,
    {
        let before = self.snapshot(map);
        if change(self, map) {
            self.history.push(before);
            self.future.clear();
            true
        } else {
            // A refused change of several records (a group move or delete) may have done part of
            // its work: put everything back, keeping the selection the caller had.
            let group = self.group.clone();
            if self.snapshot(map) != before {
                self.restore(map, before);
            }
            self.group = group;
            false
        }
    }

    /// Hand the project-wide History one named placement step (UX-06). Called exactly where the
    /// placement history takes its snapshot, never on an undo or a redo.
    fn note_step(&mut self, name: String) {
        self.steps
            .note(crate::ui::history::Owner::MapPlacements, name);
    }

    /// Whether there is an edit to undo.
    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    /// Whether there is an undone edit to redo.
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Undo the last placement edit.
    pub fn undo(&mut self, map: &mut OpenMap) -> bool {
        let Some(before) = self.history.pop() else {
            return false;
        };
        let current = self.snapshot(map);
        self.future.push(current);
        self.restore(map, before);
        self.epoch = self.epoch.saturating_add(1);
        self.pending.extend(OWNED_FAMILIES);
        self.status = Some("undone: a placement edit".to_string());
        self.sync(map);
        true
    }

    /// Redo the last undone placement edit.
    pub fn redo(&mut self, map: &mut OpenMap) -> bool {
        let Some(after) = self.future.pop() else {
            return false;
        };
        let current = self.snapshot(map);
        self.history.push(current);
        self.restore(map, after);
        self.epoch = self.epoch.saturating_add(1);
        self.pending.extend(OWNED_FAMILIES);
        self.status = Some("redone: a placement edit".to_string());
        self.sync(map);
        true
    }

    /// Place the held pick at a cell, or a start point when the pick is one. A building goes
    /// through the map's own starting-buildings list.
    pub fn place(&mut self, map: &mut OpenMap, cell: (u16, u16)) -> bool {
        let Some(pick) = self.held.clone() else {
            self.status =
                Some("nothing is held: pick a building, unit or object first".to_string());
            return false;
        };
        self.place_pick(map, &pick, cell)
    }

    /// Place one pick (the palette's row) at a cell.
    pub fn place_pick(&mut self, map: &mut OpenMap, pick: &Pick, cell: (u16, u16)) -> bool {
        let (x, y) = cell;
        if x >= map.side() || y >= map.side() {
            self.status = Some(format!(
                "cell ({x}, {y}) is outside the {}² map",
                map.side()
            ));
            return false;
        }
        if let Some(note) = self.family_note(pick.family).map(str::to_string) {
            self.status = Some(note);
            return false;
        }
        if pick.family == Family::Object && is_monument_type(pick.id) {
            // A monument is a record of its own chunk (0x1E); an object record of its type is
            // kept in the file but nothing draws it.
            self.status = Some(format!(
                "{} is a monument, not an ordinary object: place it from the Monuments family \
                 (an object record of it would stay invisible)",
                pick.name
            ));
            return false;
        }
        // The rule of EDITOR-PLACE-03: a placement never lands where the game cannot hold it.
        if let valid::Verdict::Invalid(why) =
            self.verdict_for(map, pick.family, pick.id, pick.angle, (x, y), &[])
        {
            self.status = Some(format!("{} cannot stand at ({x}, {y}): {why}", pick.name));
            return false;
        }
        self.pending_note = None;
        let result = self.edit(map, |state, map| state.place_record(map, pick, (x, y)));
        if result {
            self.group.clear();
            self.epoch = self.epoch.saturating_add(1);
            self.pending.insert(pick.family);
            let mut line = self.placed_line(pick, (x, y));
            if pick.family == Family::Object
                && !super::palette::placeable(crate::catalog::Kind::Objects, pick.id)
            {
                line.push_str(
                    "; the map loader does not place this object type (its id is outside the \
                     ranges it accepts)",
                );
            }
            self.status = Some(line);
            self.note_step(format!("placed {} at ({x}, {y})", pick.name));
            self.sync(map);
        }
        result
    }

    /// The status line a successful placement writes. A start point whose typed name the loaded
    /// database does not hold says so: the map stores a text id, and a new name needs a database
    /// row (MAP-01-P2).
    fn placed_line(&self, pick: &Pick, cell: (u16, u16)) -> String {
        let (x, y) = cell;
        let mut line = format!("placed {} at ({x}, {y})", pick.name);
        if pick.family == Family::StartPoint {
            let unnamed = self
                .selection
                .index()
                .and_then(|index| self.start_name_id(index))
                .is_some_and(|id| id == 0);
            let typed = self.new_start_name.trim();
            if unnamed && !typed.is_empty() {
                line.push_str(&format!(
                    "; \"{typed}\" has no text row and none could be created: the map's start \
                     point stays unnamed"
                ));
            }
            if let Some(note) = &self.pending_note {
                line.push_str(&format!("; {note}"));
            }
        }
        line
    }

    /// Place a faction's start kit around a map start point (the Faction editor's AI & start
    /// tab button and the `faction:place-start-kit` step share this): each kit building into
    /// chunk `0xB` on a ring around `start`, owned by `seat`, the faction's race, level 1 —
    /// complete and unpaid as the engine places them (RTS-01-41). One undo step for the whole
    /// kit; returns how many buildings were placed.
    pub fn place_start_kit(
        &mut self,
        map: &mut OpenMap,
        kit: &[u8],
        race: u8,
        seat: u16,
        start: (u16, u16),
    ) -> Result<usize, String> {
        let side = map.side();
        // The monument is not placed here: a monument kind does not fit the chunk's u8
        // building type, and the seat's monument is placed by the object placement.
        let ring: [(i64, i64); 9] = [
            (0, 0),
            (4, 0),
            (-4, 0),
            (0, 4),
            (0, -4),
            (4, 4),
            (-4, -4),
            (4, -4),
            (-4, 4),
        ];
        let (sx, sy) = (i64::from(start.0), i64::from(start.1));
        let mut placed = 0usize;
        let mut failure: Option<String> = None;
        let ok = self.edit(map, |_state, map| {
            for (index, kind) in kit.iter().enumerate() {
                let Some((dx, dy)) = ring.get(index) else {
                    break;
                };
                let x = (sx + dx).clamp(2, i64::from(side) - 3) as u16;
                let y = (sy + dy).clamp(2, i64::from(side) - 3) as u16;
                let building = crate::terrain::startbuildings::StartBuilding {
                    x,
                    y,
                    angle: 0,
                    owner: seat,
                    building_type: *kind,
                    level: 1,
                    race,
                };
                match map.start_buildings_mut().add(building, side) {
                    Ok(_) => placed += 1,
                    Err(e) => {
                        failure = Some(format!("building {} at ({x},{y}): {e}", index + 1));
                        return false;
                    }
                }
            }
            true
        });
        if !ok {
            return Err(failure.unwrap_or_else(|| "the map refused the placement".to_string()));
        }
        self.epoch = self.epoch.saturating_add(1);
        self.pending.insert(Family::Building);
        let line = format!(
            "the start kit: {placed} building{} at ({}, {}), owner {seat}",
            crate::ui::widgets::plural_suffix(placed),
            start.0,
            start.1
        );
        self.status = Some(line.clone());
        self.note_step(line);
        self.sync(map);
        Ok(placed)
    }

    /// The placement itself, inside [`PlaceState::edit`].
    fn place_record(&mut self, map: &mut OpenMap, pick: &Pick, cell: (u16, u16)) -> bool {
        let (x, y) = cell;
        match pick.family {
            Family::Building => {
                let Ok(kind) = u8::try_from(pick.id) else {
                    self.status = Some(format!("{} is not a building type", pick.id));
                    return false;
                };
                let building = crate::terrain::startbuildings::StartBuilding {
                    x,
                    y,
                    angle: pick.angle,
                    owner: 0,
                    building_type: kind,
                    level: 1,
                    race: 0,
                };
                let side = map.side();
                match map.start_buildings_mut().add(building, side) {
                    Ok(index) => {
                        self.selection = Selection::Building(index);
                        true
                    }
                    Err(e) => {
                        self.status = Some(e.to_string());
                        false
                    }
                }
            }
            Family::StartPoint => {
                let name = self.new_start_name.trim().to_string();
                let (dword4, note) = self.start_name_id_for(&name);
                self.pending_note = note;
                match self.start_points_push(StartPointRecord {
                    word0: x,
                    word2: y,
                    dword4,
                }) {
                    Some(index) => {
                        self.selection = Selection::StartPoint(index);
                        true
                    }
                    None => false,
                }
            }
            family => {
                let angle = pick.angle;
                let index = match family {
                    Family::Unit => {
                        let version = self.version_of(Family::Unit);
                        self.units_push(Unit {
                            x,
                            y,
                            word4: angle,
                            unit: pick.id,
                            word8: 0,
                            word10: 0,
                            owner_clan: 0,
                            byte13: (version >= 5).then_some(0),
                        })
                    }
                    Family::Object => {
                        let version = self.version_of(Family::Object);
                        self.objects_push(WorldObject {
                            x,
                            y,
                            object: pick.id,
                            pos: angle,
                            dword8: (version >= 4).then_some(0),
                            word12: (version >= 5).then_some(0),
                            word14: (version >= 6).then_some(0),
                        })
                    }
                    Family::Monument => self.monuments_push(Monument {
                        x,
                        y,
                        object: pick.id,
                        word6: angle,
                        byte8: 0,
                    }),
                    Family::Portal => self.portals_push(Portal {
                        x,
                        y,
                        word4: angle,
                        prop: 0,
                    }),
                    _ => None,
                };
                match index {
                    Some(index) => {
                        self.selection = Selection::at(family, index);
                        true
                    }
                    None => false,
                }
            }
        }
    }

    /// The text id a start point's typed name names. A name the database has no row for gets one
    /// created in the project mod's `data/2016.json` (MAP-01-P2: the record stores an id, never a
    /// string) — the campaign module's own new-text-row writer. The note says which happened.
    fn start_name_id_for(&mut self, name: &str) -> (u32, Option<String>) {
        if name.is_empty() {
            return (0, None);
        }
        if let Some(id) = self.text_ids.get(name).copied() {
            return (u32::from(id), None);
        }
        match self.create_text_row(name) {
            Ok(id) => (
                u32::from(id),
                Some(format!(
                    "created the text row {id} for \"{name}\" in the mod's data/2016.json"
                )),
            ),
            Err(e) => (
                0,
                Some(format!(
                    "\"{name}\" has no text row and one could not be created ({e}); the start \
                     point stays unnamed"
                )),
            ),
        }
    }

    /// Write one new chunk-2016 row for `name` into the project mod and index it locally.
    fn create_text_row(&mut self, name: &str) -> Result<u16, String> {
        let (Some(install), Some(mod_dir)) = (self.install.clone(), self.mod_dir.clone()) else {
            return Err("no install or project folder is set".to_string());
        };
        let data = crate::campaign::data::CampaignData::load(&install, Some(&mod_dir))?;
        let Some(text_id) = crate::campaign::edit::NewText::free_ids(&data, 1)
            .first()
            .copied()
        else {
            return Err("the text table has no free id".to_string());
        };
        let new = crate::campaign::edit::NewText {
            text_id,
            tag: String::new(),
            text: name.to_string(),
            language: crate::campaign::data::DEFAULT_LANGUAGE,
        };
        new.check(&data)?;
        crate::campaign::edit::write_new_texts(&data, &[new], &mod_dir)?;
        self.texts.insert(text_id, name.to_string());
        self.text_ids.insert(name.to_string(), text_id);
        Ok(text_id)
    }

    fn version_of(&self, family: Family) -> u16 {
        self.stores
            .iter()
            .find(|(f, _)| *f == family)
            .and_then(|(_, store)| store.meta.as_ref())
            .map(|meta| meta.version)
            .unwrap_or(1)
    }

    fn units_push(&mut self, record: Unit) -> Option<usize> {
        self.units.push(record);
        Some(self.units.len() - 1)
    }

    fn objects_push(&mut self, record: WorldObject) -> Option<usize> {
        self.objects.push(record);
        Some(self.objects.len() - 1)
    }

    fn monuments_push(&mut self, record: Monument) -> Option<usize> {
        self.monuments.push(record);
        Some(self.monuments.len() - 1)
    }

    fn portals_push(&mut self, record: Portal) -> Option<usize> {
        self.portals.push(record);
        Some(self.portals.len() - 1)
    }

    fn start_points_push(&mut self, record: StartPointRecord) -> Option<usize> {
        self.start_points.push(record);
        Some(self.start_points.len() - 1)
    }

    /// Move the selected record to a cell.
    pub fn move_selected(&mut self, map: &mut OpenMap, cell: (u16, u16)) -> bool {
        let selection = self.selection;
        if selection == Selection::None {
            return false;
        }
        let (x, y) = cell;
        if x >= map.side() || y >= map.side() {
            self.status = Some(format!(
                "cell ({x}, {y}) is outside the {}² map",
                map.side()
            ));
            return false;
        }
        let Some(from) = self.cell_of(map, selection) else {
            return false;
        };
        let delta = (
            i32::from(x) - i32::from(from.0),
            i32::from(y) - i32::from(from.1),
        );
        let targets = match self.group_targets(map, delta) {
            Ok(targets) => targets,
            Err(why) => {
                self.status = Some(why);
                return false;
            }
        };
        let moved = self.edit(map, |state, map| {
            targets
                .iter()
                .all(|(record, cell)| state.move_record(map, *record, *cell))
        });
        if moved {
            for (record, _) in &targets {
                if let Some(family) = record.family() {
                    self.pending.insert(family);
                }
            }
            let line = if targets.len() > 1 {
                format!(
                    "moved {} records by ({}, {})",
                    targets.len(),
                    delta.0,
                    delta.1
                )
            } else {
                format!("moved to ({x}, {y})")
            };
            self.status = Some(line.clone());
            self.note_step(line);
            self.sync(map);
        }
        moved
    }

    /// Nudge the selection (the whole group) by `(dx, dy)` cells (the arrow keys): a cell is the
    /// finest step a record stores (EDITOR-PLACE-06). The placement rule judges every record.
    pub fn nudge_selected(&mut self, map: &mut OpenMap, dx: i32, dy: i32) -> bool {
        let Some(from) = self.cell_of(map, self.selection) else {
            return false;
        };
        let (Some(nx), Some(ny)) = (
            i32::from(from.0).checked_add(dx),
            i32::from(from.1).checked_add(dy),
        ) else {
            self.status = Some("the nudge would leave the map".to_string());
            return false;
        };
        let (Ok(x), Ok(y)) = (u16::try_from(nx), u16::try_from(ny)) else {
            self.status = Some("the nudge would leave the map".to_string());
            return false;
        };
        self.move_selected(map, (x, y))
    }

    fn move_record(&mut self, map: &mut OpenMap, selection: Selection, cell: (u16, u16)) -> bool {
        let (x, y) = cell;
        match selection {
            Selection::None => false,
            Selection::Building(i) => {
                let side = map.side();
                match map.start_buildings_mut().move_to(i, x, y, side) {
                    Ok(()) => true,
                    Err(e) => {
                        self.status = Some(e.to_string());
                        false
                    }
                }
            }
            Selection::Unit(i) => match self.units.get_mut(i) {
                Some(r) => {
                    r.x = x;
                    r.y = y;
                    true
                }
                None => false,
            },
            Selection::Object(i) => match self.objects.get_mut(i) {
                Some(r) => {
                    r.x = x;
                    r.y = y;
                    true
                }
                None => false,
            },
            Selection::Monument(i) => match self.monuments.get_mut(i) {
                Some(r) => {
                    r.x = x;
                    r.y = y;
                    true
                }
                None => false,
            },
            Selection::Portal(i) => match self.portals.get_mut(i) {
                Some(r) => {
                    r.x = x;
                    r.y = y;
                    true
                }
                None => false,
            },
            Selection::StartPoint(i) => match self.start_points.get_mut(i) {
                Some(r) => {
                    r.word0 = x;
                    r.word2 = y;
                    true
                }
                None => false,
            },
        }
    }

    /// Delete the selected record.
    pub fn delete_selected(&mut self, map: &mut OpenMap) -> bool {
        let selection = self.selection;
        if selection == Selection::None {
            return false;
        }
        // Highest index first per family, so a removal never shifts a record still to go.
        let mut doomed = self.selected();
        doomed.sort_by_key(|s| (s.family(), std::cmp::Reverse(s.index())));
        let count = doomed.len();
        let deleted = self.edit(map, |state, map| {
            doomed
                .iter()
                .all(|record| state.delete_record(map, *record))
        });
        if deleted {
            for record in &doomed {
                if let Some(family) = record.family() {
                    self.pending.insert(family);
                }
            }
            self.selection = Selection::None;
            self.group.clear();
            self.epoch = self.epoch.saturating_add(1);
            self.status = Some(if count > 1 {
                format!("deleted {count} records (Undo brings them back)")
            } else {
                "deleted (Undo brings it back)".to_string()
            });
            self.note_step(if count > 1 {
                format!("deleted {count} records")
            } else {
                "deleted a record".to_string()
            });
            self.sync(map);
        }
        deleted
    }

    fn delete_record(&mut self, map: &mut OpenMap, selection: Selection) -> bool {
        let Some(index) = selection.index() else {
            return false;
        };
        match selection.family() {
            Some(Family::Building) => map.start_buildings_mut().remove(index).is_ok(),
            Some(Family::Unit) => {
                index < self.units.len() && {
                    self.units.remove(index);
                    true
                }
            }
            Some(Family::Object) => {
                index < self.objects.len() && {
                    self.objects.remove(index);
                    true
                }
            }
            Some(Family::Monument) => {
                index < self.monuments.len() && {
                    self.monuments.remove(index);
                    true
                }
            }
            Some(Family::Portal) => {
                index < self.portals.len() && {
                    self.portals.remove(index);
                    true
                }
            }
            Some(Family::StartPoint) => {
                index < self.start_points.len() && {
                    self.start_points.remove(index);
                    true
                }
            }
            None => false,
        }
    }

    /// Turn the selected record by `delta` whole degrees (Ctrl+wheel). A family without an angle
    /// says so and does nothing.
    pub fn rotate_selected(&mut self, map: &mut OpenMap, delta: i32) -> bool {
        let selection = self.selection;
        let Some(family) = selection.family() else {
            return false;
        };
        if !family.stores_rotation() {
            self.status = Some(format!(
                "a {} has no stored rotation: its record carries no angle field",
                family.label().to_lowercase()
            ));
            return false;
        }
        let turned = self.edit(map, |state, map| state.rotate_record(map, selection, delta));
        if turned {
            if let Some(family) = selection.family() {
                self.pending.insert(family);
            }
            let angle = self.angle_of(map, selection).unwrap_or(0);
            self.status = Some(format!("turned to {angle}°"));
            self.note_step(format!("turned to {angle}°"));
            self.sync(map);
        }
        turned
    }

    fn rotate_record(&mut self, map: &mut OpenMap, selection: Selection, delta: i32) -> bool {
        let turn = |angle: u16| -> u16 {
            let turned = i32::from(angle) + delta;
            u16::try_from(turned.rem_euclid(360)).unwrap_or(0)
        };
        match selection {
            Selection::None => false,
            Selection::Building(i) => {
                let angle = map
                    .start_buildings()
                    .records()
                    .get(i)
                    .map(|b| turn(b.angle));
                match angle {
                    Some(angle) => map.start_buildings_mut().set_angle(i, angle).is_ok(),
                    None => false,
                }
            }
            Selection::Unit(i) => match self.units.get_mut(i) {
                Some(r) => {
                    r.word4 = turn(r.word4);
                    true
                }
                None => false,
            },
            Selection::Object(i) => match self.objects.get_mut(i) {
                Some(r) => {
                    r.pos = turn(r.pos);
                    true
                }
                None => false,
            },
            Selection::Monument(i) => match self.monuments.get_mut(i) {
                Some(r) => {
                    r.word6 = turn(r.word6);
                    true
                }
                None => false,
            },
            Selection::Portal(i) => match self.portals.get_mut(i) {
                Some(r) => {
                    r.word4 = turn(r.word4);
                    true
                }
                None => false,
            },
            Selection::StartPoint(_) => false,
        }
    }

    /// Why the selected record cannot be sized (Shift+wheel). True for every family, because no
    /// placement chunk stores a size (MAP-01-P1).
    pub fn sizing_note(&self) -> &'static str {
        let family = self
            .held
            .as_ref()
            .map(|pick| pick.family)
            .or_else(|| self.selection.family());
        match family {
            Some(family) if !family.stores_size() => {
                "this kind has no stored size: the map record has no size field \
                 (a unit's size is its creature row's Scaling, an object's its type's own scale)"
            }
            _ => "nothing is selected",
        }
    }

    /// Turn the held type before it is placed (Ctrl+wheel with nothing selected). A family without
    /// an angle field says so.
    pub fn rotate_held(&mut self, delta: i32) -> bool {
        let Some(family) = self.held.as_ref().map(|pick| pick.family) else {
            return false;
        };
        if !family.stores_rotation() {
            self.status = Some(format!(
                "a {} has no stored rotation: its record carries no angle field",
                family.label().to_lowercase()
            ));
            return false;
        }
        let Some(pick) = self.held.as_mut() else {
            return false;
        };
        let turned = (i32::from(pick.angle) + delta).rem_euclid(360);
        pick.angle = u16::try_from(turned).unwrap_or(0);
        self.status = Some(format!("{} will be placed at {}°", pick.name, pick.angle));
        true
    }

    /// Duplicate the selected record one cell along +x (Ctrl+D).
    /// Copy the selection with its multi-selection group onto the clipboard (EDAUD-48). The
    /// records keep every field (type, angle, owner, texts); the cells are stored relative to
    /// the set's smallest cell, so a paste keeps the layout.
    pub fn copy_selection(&mut self, map: &OpenMap) {
        let mut picks: Vec<Selection> = vec![self.selection];
        picks.extend(self.group.iter().copied());
        picks.retain(|pick| *pick != Selection::None);
        picks.sort();
        picks.dedup();
        let mut records: Vec<ClipRecord> = Vec::new();
        for pick in picks {
            let Some(family) = pick.family() else {
                continue;
            };
            let Some(data) = self.clip_data(map, pick) else {
                continue;
            };
            let (x, y) = data.cell();
            records.push(ClipRecord {
                family,
                dx: i32::from(x),
                dy: i32::from(y),
                record: data,
            });
        }
        if records.is_empty() {
            self.status = Some("nothing is selected to copy".to_string());
            return;
        }
        // The origin: the smallest copied cell, so the paste lands the set on the cursor.
        let ox = records.iter().map(|r| r.dx).min().unwrap_or(0);
        let oy = records.iter().map(|r| r.dy).min().unwrap_or(0);
        for record in &mut records {
            record.dx -= ox;
            record.dy -= oy;
        }
        let count = records.len();
        self.clipboard = records;
        self.status = Some(format!(
            "copied {} to the clipboard: paste with Ctrl+V",
            crate::ui::widgets::plural(count, "placement", "placements")
        ));
    }

    /// One selection's record as a clipboard entry's data.
    fn clip_data(&self, map: &OpenMap, pick: Selection) -> Option<ClipData> {
        match pick {
            Selection::None => None,
            Selection::Building(i) => map
                .start_buildings()
                .records()
                .get(i)
                .copied()
                .map(ClipData::Building),
            Selection::Unit(i) => self.units.get(i).copied().map(ClipData::Unit),
            Selection::Object(i) => self.objects.get(i).copied().map(ClipData::Object),
            Selection::Monument(i) => self.monuments.get(i).copied().map(ClipData::Monument),
            Selection::Portal(i) => self.portals.get(i).copied().map(ClipData::Portal),
            Selection::StartPoint(i) => self.start_points.get(i).copied().map(ClipData::StartPoint),
        }
    }

    /// Paste the clipboard at `cell` (EDAUD-48): one edit - one undo step - whose records land
    /// with their stored offsets, each judged by the same placement rule a fresh placement is.
    /// The pasted set is selected, so a following drag moves it together. The clipboard keeps
    /// its contents, so one copy can be pasted many times.
    pub fn paste_clipboard(&mut self, map: &mut OpenMap, cell: (u16, u16)) -> bool {
        if self.clipboard.is_empty() {
            self.status = Some("the clipboard is empty: copy something first".to_string());
            return false;
        }
        // Every record is judged before the first one is written, so a refused paste changes
        // nothing (the same all-or-nothing rule a group move keeps).
        for record in self.clipboard.clone().iter() {
            let x = i64::from(cell.0) + i64::from(record.dx);
            let y = i64::from(cell.1) + i64::from(record.dy);
            let side = i64::from(map.side());
            if x < 0 || y < 0 || x >= side || y >= side {
                self.status = Some("the paste would stand outside the map".to_string());
                return false;
            }
            let (id, angle) = match &record.record {
                ClipData::Building(b) => (u16::from(b.building_type), b.angle),
                ClipData::Unit(r) => (r.unit, r.word4),
                ClipData::Object(r) => (r.object, r.pos),
                ClipData::Monument(r) => (r.object, r.word6),
                ClipData::Portal(_) | ClipData::StartPoint(_) => (0, 0),
            };
            if let valid::Verdict::Invalid(why) = self.verdict_for(
                map,
                record.family,
                id,
                angle,
                (
                    u16::try_from(x).unwrap_or(u16::MAX),
                    u16::try_from(y).unwrap_or(u16::MAX),
                ),
                &[],
            ) {
                self.status = Some(format!("cannot paste there: {why}"));
                return false;
            }
        }
        let pasted = self.clipboard.len();
        let done = self.edit(map, |state, map| state.paste_records(map, cell));
        if done {
            self.epoch = self.epoch.saturating_add(1);
            let families: std::collections::BTreeSet<Family> =
                self.clipboard.iter().map(|r| r.family).collect();
            self.pending.extend(families);
            self.status = Some(format!(
                "pasted {} at {},{}",
                crate::ui::widgets::plural(pasted, "placement", "placements"),
                cell.0,
                cell.1
            ));
            self.note_step(format!(
                "pasted {} from the clipboard",
                crate::ui::widgets::plural(pasted, "placement", "placements")
            ));
            self.sync(map);
        }
        done
    }

    /// Write the clipboard's records in (the [`Self::edit`] closure): each family's add path is
    /// the one `duplicate_record` uses, at the paste target instead of one cell to the right.
    fn paste_records(&mut self, map: &mut OpenMap, at: (u16, u16)) -> bool {
        let side = map.side();
        let clip = self.clipboard.clone();
        let mut first: Option<Selection> = None;
        let mut group: Vec<Selection> = Vec::new();
        for record in &clip {
            let x = i64::from(at.0) + i64::from(record.dx);
            let y = i64::from(at.1) + i64::from(record.dy);
            let Ok(x) = u16::try_from(x) else {
                return false;
            };
            let Ok(y) = u16::try_from(y) else {
                return false;
            };
            let selection = match &record.record {
                ClipData::Building(b) => {
                    let mut b = *b;
                    b.x = x;
                    b.y = y;
                    match map.start_buildings_mut().add(b, side) {
                        Ok(new) => Selection::Building(new),
                        Err(_) => return false,
                    }
                }
                ClipData::Unit(mut r) => {
                    r.x = x;
                    r.y = y;
                    self.units.push(r);
                    Selection::Unit(self.units.len() - 1)
                }
                ClipData::Object(mut r) => {
                    r.x = x;
                    r.y = y;
                    self.objects.push(r);
                    Selection::Object(self.objects.len() - 1)
                }
                ClipData::Monument(mut r) => {
                    r.x = x;
                    r.y = y;
                    self.monuments.push(r);
                    Selection::Monument(self.monuments.len() - 1)
                }
                ClipData::Portal(mut r) => {
                    r.x = x;
                    r.y = y;
                    self.portals.push(r);
                    Selection::Portal(self.portals.len() - 1)
                }
                ClipData::StartPoint(mut r) => {
                    r.word0 = x;
                    r.word2 = y;
                    self.start_points.push(r);
                    Selection::StartPoint(self.start_points.len() - 1)
                }
            };
            if first.is_none() {
                first = Some(selection);
            } else {
                group.push(selection);
            }
        }
        self.selection = first.unwrap_or(Selection::None);
        self.group = group;
        true
    }

    /// Duplicate the selected record one cell along +x (Ctrl+D).
    pub fn duplicate_selected(&mut self, map: &mut OpenMap) -> bool {
        let selection = self.selection;
        if selection == Selection::None {
            return false;
        }
        // Every family is judged by the same placement rule as a fresh placement and a move.
        // In particular a copy may not land on another unit, in water, or over a building while
        // Allow overlap is off; an object copy may not take an occupied object anchor.
        if let (Some(family), Some(from)) = (selection.family(), self.cell_of(map, selection)) {
            let to = (from.0.saturating_add(1), from.1);
            if let valid::Verdict::Invalid(why) = self.verdict_for(
                map,
                family,
                self.type_of(map, selection).unwrap_or(0),
                self.angle_of(map, selection).unwrap_or(0),
                to,
                &[],
            ) {
                self.status = Some(format!("cannot duplicate there: {why}"));
                return false;
            }
        }
        let duplicated = self.edit(map, |state, map| state.duplicate_record(map, selection));
        if duplicated {
            self.group.clear();
            self.epoch = self.epoch.saturating_add(1);
            if let Some(family) = selection.family() {
                self.pending.insert(family);
            }
            self.status = Some("duplicated one cell to the right".to_string());
            self.note_step("duplicated a record".to_string());
            self.sync(map);
        }
        duplicated
    }

    fn duplicate_record(&mut self, map: &mut OpenMap, selection: Selection) -> bool {
        let Some(index) = selection.index() else {
            return false;
        };
        let side = map.side();
        let copy = |record: &crate::terrain::startbuildings::StartBuilding| {
            let mut b = *record;
            b.x = b.x.saturating_add(1);
            b
        };
        match selection.family() {
            Some(Family::Building) => {
                let Some(record) = map.start_buildings().records().get(index).copied() else {
                    return false;
                };
                if record.x.saturating_add(1) >= side {
                    self.status = Some("the copy would stand outside the map".to_string());
                    return false;
                }
                match map.start_buildings_mut().add(copy(&record), side) {
                    Ok(new) => {
                        self.selection = Selection::Building(new);
                        true
                    }
                    Err(e) => {
                        self.status = Some(e.to_string());
                        false
                    }
                }
            }
            Some(Family::Unit) => {
                let Some(mut record) = self.units.get(index).copied() else {
                    return false;
                };
                if record.x.saturating_add(1) >= side {
                    self.status = Some("the copy would stand outside the map".to_string());
                    return false;
                }
                record.x += 1;
                self.units.push(record);
                self.selection = Selection::Unit(self.units.len() - 1);
                true
            }
            Some(Family::Object) => {
                let Some(mut record) = self.objects.get(index).copied() else {
                    return false;
                };
                if record.x.saturating_add(1) >= side {
                    self.status = Some("the copy would stand outside the map".to_string());
                    return false;
                }
                record.x += 1;
                self.objects.push(record);
                self.selection = Selection::Object(self.objects.len() - 1);
                true
            }
            Some(Family::Monument) => {
                let Some(mut record) = self.monuments.get(index).copied() else {
                    return false;
                };
                if record.x.saturating_add(1) >= side {
                    self.status = Some("the copy would stand outside the map".to_string());
                    return false;
                }
                record.x += 1;
                self.monuments.push(record);
                self.selection = Selection::Monument(self.monuments.len() - 1);
                true
            }
            Some(Family::Portal) => {
                let Some(mut record) = self.portals.get(index).copied() else {
                    return false;
                };
                if record.x.saturating_add(1) >= side {
                    self.status = Some("the copy would stand outside the map".to_string());
                    return false;
                }
                record.x += 1;
                self.portals.push(record);
                self.selection = Selection::Portal(self.portals.len() - 1);
                true
            }
            Some(Family::StartPoint) => {
                let Some(mut record) = self.start_points.get(index).copied() else {
                    return false;
                };
                if record.word0.saturating_add(1) >= side {
                    self.status = Some("the copy would stand outside the map".to_string());
                    return false;
                }
                record.word0 += 1;
                self.start_points.push(record);
                self.selection = Selection::StartPoint(self.start_points.len() - 1);
                true
            }
            None => false,
        }
    }

    /// The record whose cell is nearest `cell` within `radius` cells, preferring the smaller
    /// distance and, at a tie, units over objects over buildings over monuments over portals over
    /// start points (the click's precedence).
    pub fn pick(&self, map: &OpenMap, cell: (u16, u16), radius: i32) -> Selection {
        let mut best: Option<(i32, u8, Selection)> = None;
        let mut consider = |family: Family, index: usize, at: (u16, u16)| {
            let dx = i32::from(at.0) - i32::from(cell.0);
            let dy = i32::from(at.1) - i32::from(cell.1);
            let distance = dx.abs().max(dy.abs());
            if distance > radius {
                return;
            }
            let rank = match family {
                Family::Unit => 0,
                Family::Object => 1,
                Family::Building => 2,
                Family::Monument => 3,
                Family::Portal => 4,
                Family::StartPoint => 5,
            };
            let candidate = (distance, rank, Selection::at(family, index));
            if best
                .as_ref()
                .is_none_or(|(d, r, _)| (distance, rank) < (*d, *r))
            {
                best = Some(candidate);
            }
        };
        for (index, record) in self.units.iter().enumerate() {
            consider(Family::Unit, index, (record.x, record.y));
        }
        for (index, record) in self.objects.iter().enumerate() {
            consider(Family::Object, index, (record.x, record.y));
        }
        for (index, record) in map.start_buildings().records().iter().enumerate() {
            consider(Family::Building, index, (record.x, record.y));
        }
        for (index, record) in self.monuments.iter().enumerate() {
            consider(Family::Monument, index, (record.x, record.y));
        }
        for (index, record) in self.portals.iter().enumerate() {
            consider(Family::Portal, index, (record.x, record.y));
        }
        for (index, record) in self.start_points.iter().enumerate() {
            consider(Family::StartPoint, index, (record.word0, record.word2));
        }
        best.map_or(Selection::None, |(_, _, selection)| selection)
    }

    /// Every record at a cell, in the click's precedence order (Tab cycles through them).
    pub fn records_at(&self, map: &OpenMap, cell: (u16, u16)) -> Vec<Selection> {
        let mut out = Vec::new();
        let mut push = |selection: Selection, at: (u16, u16)| {
            if at == cell && !out.contains(&selection) {
                out.push(selection);
            }
        };
        for (index, record) in self.units.iter().enumerate() {
            push(Selection::Unit(index), (record.x, record.y));
        }
        for (index, record) in self.objects.iter().enumerate() {
            push(Selection::Object(index), (record.x, record.y));
        }
        for (index, record) in map.start_buildings().records().iter().enumerate() {
            push(Selection::Building(index), (record.x, record.y));
        }
        for (index, record) in self.monuments.iter().enumerate() {
            push(Selection::Monument(index), (record.x, record.y));
        }
        for (index, record) in self.portals.iter().enumerate() {
            push(Selection::Portal(index), (record.x, record.y));
        }
        for (index, record) in self.start_points.iter().enumerate() {
            push(Selection::StartPoint(index), (record.word0, record.word2));
        }
        out
    }

    /// Select the record at a cell (the click), or `None` when the cell holds nothing.
    pub fn select_at(&mut self, map: &OpenMap, cell: (u16, u16)) -> Selection {
        let picked = self.pick(map, cell, 1);
        self.selection = picked;
        picked
    }

    /// Cycle the selection through the records under a cell (Tab).
    pub fn cycle_at(&mut self, map: &OpenMap, cell: (u16, u16)) -> Selection {
        let records = self.records_at(map, cell);
        if records.is_empty() {
            self.selection = Selection::None;
            return Selection::None;
        }
        let next = records
            .iter()
            .position(|s| *s == self.selection)
            .map_or(0, |at| (at + 1) % records.len());
        self.selection = records.get(next).copied().unwrap_or(Selection::None);
        self.selection
    }

    /// A unit record's own data, for the scene ([`super::scene`]).
    pub fn unit_records(&self) -> &[Unit] {
        &self.units
    }

    /// A start point's record, for the scene.
    pub fn start_point_records(&self) -> &[StartPointRecord] {
        &self.start_points
    }

    /// The scene node whose silhouette (the shine-through outline) shows the selection: a unit's
    /// or a start point's own node; `None` for the records the static scene draws.
    pub fn silhouette_node(&self) -> Option<usize> {
        match self.selection {
            Selection::Unit(i) => self.handles.unit_node(i).map(|(_, body, _)| body),
            Selection::StartPoint(i) => self.handles.start_node(i),
            _ => None,
        }
    }

    /// The number of structural edits: the shell adds it to the scene's rebuild signature, so a
    /// place, a delete or a duplicate rebuilds and a move or a rotation does not.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// A cheap signature of what the scene's placed nodes were built from: the counts and the
    /// unit types, never a cell or an angle (a drag must not rebuild).
    pub fn scene_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.units.len().hash(&mut hash);
        self.start_points.len().hash(&mut hash);
        self.epoch.hash(&mut hash);
        let mut types: Vec<u16> = self.units.iter().map(|r| r.unit).collect();
        types.sort_unstable();
        types.dedup();
        types.hash(&mut hash);
        hash.finish()
    }

    /// Write the records of `families` into the document's own views, so the static scene draws a
    /// placed object, monument, portal or building marker at its new cell (the units are this
    /// module's own nodes). Buildings stay the map's list.
    fn sync_document(&self, map: &mut OpenMap, families: &BTreeSet<Family>) {
        let object_version = self.version_of(Family::Object);
        let doc = map.document_mut();
        if families.contains(&Family::Unit) {
            doc.views.objects = self
                .units
                .iter()
                .map(|r| sf_map::ObjectPlacement {
                    w0: r.x,
                    w1: r.y,
                    w2: r.word4,
                    w3: r.unit,
                    w4: r.word8,
                    w5: r.word10,
                    tail: match r.byte13 {
                        Some(byte) => vec![r.owner_clan, byte],
                        None => vec![r.owner_clan],
                    },
                })
                .collect();
        }
        if families.contains(&Family::Object) {
            doc.views.world_objects = self
                .objects
                .iter()
                .map(|r| sf_map::WorldObjectPlacement {
                    id_low: r.x,
                    id_high: r.y,
                    object_type: r.object,
                    pos: r.pos,
                    v17: r.dword8,
                    v34: r.word12,
                    v35: r.word14,
                    version: u8::try_from(object_version).unwrap_or(6),
                })
                .collect();
        }
        if families.contains(&Family::Monument) {
            doc.views.specials = self
                .monuments
                .iter()
                .map(|r| sf_map::SpecialPlacement {
                    id_low: r.x,
                    id_high: r.y,
                    special_type: r.object,
                    x: r.word6,
                    y: r.byte8,
                })
                .collect();
        }
        if families.contains(&Family::Portal) {
            doc.views.portals = self
                .portals
                .iter()
                .map(|r| sf_map::PortalPlacement {
                    cell: sf_map::PackedCell::from_u32((u32::from(r.y) << 16) | u32::from(r.x)),
                    x: r.word4,
                    prop: r.prop,
                })
                .collect();
        }
        if families.contains(&Family::StartPoint) {
            doc.views.start_points = self
                .start_points
                .iter()
                .map(|r| sf_map::StartPoint {
                    w0: r.word0,
                    w1: r.word2,
                    w2: r.dword4,
                })
                .collect();
        }
    }

    /// The chunk edit one family's records now owe, or `None` when its payload is the file's.
    fn family_edit(&self, family: Family) -> Option<ChunkEdit> {
        let store = self.stores.iter().find(|(f, _)| *f == family)?.1.clone();
        let meta = store.meta?;
        let payload = self.encode_family(family)?;
        if meta.present && payload == meta.source {
            return None;
        }
        // A family the map does not carry is added only when it has records: an empty start point
        // list still encodes to its four-byte count, and adding that chunk to every map the author
        // opened would be noise.
        if !meta.present && self.count(family) == 0 {
            return None;
        }
        let compressed = meta.present && meta.flags & 1 == 1;
        Some(if meta.present {
            ChunkEdit::Replace {
                id: meta.id,
                from_version: meta.version,
                version: meta.version,
                payload,
                compressed,
            }
        } else {
            ChunkEdit::Add {
                id: meta.id,
                version: meta.version,
                payload,
                compressed: true,
            }
        })
    }

    /// The payload one family's records encode to.
    fn encode_family(&self, family: Family) -> Option<Vec<u8>> {
        let store = self.stores.iter().find(|(f, _)| *f == family)?.1.clone();
        let meta = store.meta?;
        let body = match family {
            Family::Unit => EntityRecords::Units(self.units.clone()),
            Family::Object => EntityRecords::WorldObjects(self.objects.clone()),
            Family::Monument => EntityRecords::Monuments(self.monuments.clone()),
            Family::Portal => EntityRecords::Portals(self.portals.clone()),
            Family::StartPoint => EntityRecords::StartPoints(self.start_points.clone()),
            Family::Building => return None,
        };
        let chunk = EntityChunk {
            id: meta.id,
            version: meta.version,
            flags: meta.flags,
            decompressed_size: meta.decompressed_size,
            fingerprint: String::new(),
            pristine: None,
            body,
        };
        chunk.encode_payload().ok()
    }

    /// Hand the map the chunk edits of the families the last edits touched, and keep the document's
    /// own views equal to the records of those families. Cheap: a dragged unit re-encodes the unit
    /// chunk and nothing else.
    pub fn sync(&mut self, map: &mut OpenMap) {
        if self.pending.is_empty() {
            return;
        }
        let families = std::mem::take(&mut self.pending);
        let mut ids = Vec::new();
        let mut edits = Vec::new();
        for family in &families {
            let Some((_, store)) = self.stores.iter().find(|(f, _)| f == family) else {
                continue;
            };
            let Some(meta) = store.meta.as_ref() else {
                continue;
            };
            ids.push(meta.id);
            if let Some(edit) = self.family_edit(*family) {
                edits.push(edit);
            }
        }
        map.apply_placement_chunks(&ids, edits);
        self.sync_document(map, &families);
    }

    /// Whether the records changed since the map was last handed their chunk edits.
    pub fn has_unsaved_edits(&self) -> bool {
        !self.pending.is_empty()
    }
    /// Mark the records and the map's placement chunks as saved: the payloads written are the
    /// ones a later edit is compared against.
    pub fn mark_saved(&mut self) {
        let payloads: Vec<(Family, Option<Vec<u8>>)> = self
            .stores
            .iter()
            .map(|(family, _)| (*family, self.encode_family(*family)))
            .collect();
        for (family, payload) in payloads {
            let Some(payload) = payload else {
                continue;
            };
            if let Some((_, store)) = self.stores.iter_mut().find(|(f, _)| *f == family) {
                if let Some(meta) = store.meta.as_mut() {
                    meta.source = payload;
                    meta.present = true;
                }
            }
        }
        self.pending.clear();
    }

    /// Read the install's database once and build what the panels and the figures need from it:
    /// the shared catalogue (names, race words), chunk 2016's English rows (a start point's name)
    /// and chunk 2022's race names (a clan's race). A second call for the same install is a no-op.
    pub fn set_install(
        &mut self,
        install: Option<&std::path::Path>,
        mod_dir: Option<&std::path::Path>,
    ) {
        if let Some(dir) = mod_dir {
            self.mod_dir = Some(dir.to_path_buf());
        }
        let Some(install) = install else {
            return;
        };
        if self.database.is_some() && self.install.as_deref() == Some(install) {
            return;
        }
        let cff = crate::install::data_dir(install).join("GameData.cff");
        let database = match sf_data::Database::load(&cff) {
            Ok(database) => database,
            Err(e) => {
                self.status = Some(format!("the game database does not open: {cff:?}: {e}"));
                return;
            }
        };
        self.catalog = Some(crate::catalog::Catalog::from_database(&database));
        self.texts = text_rows(&database);
        let mut by_name = std::collections::HashMap::new();
        for (id, text) in &self.texts {
            by_name.entry(text.clone()).or_insert(*id);
        }
        self.text_ids = by_name;
        self.race_names = race_names(&database, &self.texts);
        self.footprints = None;
        self.blocking_cache = None;
        self.install = Some(install.to_path_buf());
        self.database = Some(database);
    }

    /// Whether the database and the catalogue are loaded.
    pub fn has_database(&self) -> bool {
        self.database.is_some()
    }

    /// The catalogue row's name for a record's table key (a building, unit or object id).
    pub fn catalog_name(&self, family: Family, id: u16) -> Option<String> {
        let kind = super::palette::kind_of(family)?;
        let entry = self.catalog.as_ref()?.entry(kind, id)?;
        Some(entry.name.clone())
    }

    /// The race/faction word the catalogue gives a record's type (the `Race` category's label).
    pub fn race_word(&self, family: Family, id: u16) -> Option<String> {
        let kind = super::palette::kind_of(family)?;
        let entry = self.catalog.as_ref()?.entry(kind, id)?;
        entry
            .categories
            .iter()
            .find(|category| category.group == "Race")
            .map(|category| category.label.clone())
    }

    /// The game's name of a race byte (chunk 2022's `StringID` through chunk 2016), without the
    /// table's kind prefix ("Player Race Human" -> "Human").
    pub fn race_name(&self, race: u8) -> Option<String> {
        self.race_names.get(&race).cloned()
    }

    /// A text row's display name by text id (a start point's name, MAP-01-P2).
    pub fn text_of_id(&self, id: u16) -> Option<String> {
        self.texts.get(&id).cloned()
    }

    /// The text id of an exact text row, when the database has one.
    pub fn text_id_of(&self, name: &str) -> Option<u16> {
        self.text_ids.get(name).copied()
    }

    /// Hold a catalogue row as the pick: the type a ground click places. Returns whether the
    /// held pick changed.
    pub fn hold_pick(&mut self, family: Family, id: u16) -> bool {
        let name = self
            .catalog_name(family, id)
            .unwrap_or_else(|| format!("{} {id}", family.label()));
        let changed = self
            .held
            .as_ref()
            .is_none_or(|pick| pick.family != family || pick.id != id);
        self.held = Some(Pick::new(family, id, name));
        // A click is not a drag: only `begin_drag` arms the release-to-place gesture.
        self.drag = false;
        self.remember(family, id);
        changed
    }

    /// A click on a palette entry: hold it, or let it go when it is the held one already (the
    /// cursor is then the selector again). Returns whether a type is held afterwards.
    pub fn toggle_pick(&mut self, family: Family, id: u16) -> bool {
        let same = self
            .held
            .as_ref()
            .is_some_and(|pick| pick.family == family && pick.id == id);
        if same {
            self.held = None;
            self.drag = false;
            self.status = Some("let go: the cursor selects again".to_string());
            false
        } else {
            self.hold_pick(family, id);
            true
        }
    }

    /// Whether the type is one of the author's favourites.
    pub fn is_favourite(&self, family: Family, id: u16) -> bool {
        self.favourites.contains(&(family, id))
    }

    /// Star (or unstar) a type for the palette's Favourites section. Returns the new state.
    pub fn toggle_favourite(&mut self, family: Family, id: u16) -> bool {
        if self.is_favourite(family, id) {
            self.favourites.retain(|entry| *entry != (family, id));
            false
        } else {
            self.favourites.push((family, id));
            if self.favourites.len() > FAVOURITES_KEPT {
                self.favourites.remove(0);
            }
            true
        }
    }

    /// The author starts a drag of a palette entry (UX-15): the type is held, so the viewport
    /// already draws its ghost and its verdict, and a release over the map places it. Returns
    /// whether the drag started (the pick was not held already).
    pub fn begin_drag(&mut self, family: Family, id: u16) -> bool {
        let started = self
            .held
            .as_ref()
            .is_none_or(|pick| pick.family != family || pick.id != id);
        self.hold_pick(family, id);
        self.drag = true;
        started
    }

    /// The author released a dragged type over the map at `cell`: place it there and let go when
    /// the placement was allowed (a refused drop keeps the type held, with the reason in the
    /// status line, so the next click can try another cell). Returns whether a record was placed.
    pub fn drop_at(&mut self, map: &mut OpenMap, cell: (u16, u16)) -> bool {
        self.drag = false;
        let placed = self.place(map, cell);
        if placed {
            self.held = None;
        }
        placed
    }

    /// The project's mod folder (where the overlays go).
    pub fn mod_dir(&self) -> Option<&std::path::Path> {
        self.mod_dir.as_deref()
    }

    /// The unit type a viewport draws and a panel names for a unit id: a variant's base.
    pub fn display_unit(&self, unit: u16) -> u16 {
        self.art_alias.get(&unit).copied().unwrap_or(unit)
    }

    /// How many unit records name a unit id.
    pub fn units_naming(&self, unit: u16) -> usize {
        self.units.iter().filter(|r| r.unit == unit).count()
    }

    /// Point a unit record at another unit id (an instance variant or its base again), one undo
    /// step of the placement history.
    pub fn set_unit_type(&mut self, map: &mut OpenMap, index: usize, unit: u16) -> bool {
        if self.units.get(index).is_none_or(|r| r.unit == unit) {
            return false;
        }
        let changed = self.edit(map, |state, _| match state.units.get_mut(index) {
            Some(record) => {
                record.unit = unit;
                true
            }
            None => false,
        });
        if changed {
            self.epoch = self.epoch.saturating_add(1);
            self.pending.insert(Family::Unit);
            self.note_step(format!("unit {index}: type {unit}"));
            self.sync(map);
        }
        changed
    }

    /// Put a type at the front of the "Recently used" list (newest first, no repeats).
    fn remember(&mut self, family: Family, id: u16) {
        self.recent.retain(|entry| *entry != (family, id));
        self.recent.insert(0, (family, id));
        self.recent.truncate(RECENT_KEPT);
    }
}

/// How many recently used types are kept (across the families; each palette shows its own).
const RECENT_KEPT: usize = 24;

/// How many favourites the palette keeps; the oldest one goes when a new one is starred.
const FAVOURITES_KEPT: usize = 24;

/// Whether an object type is a monument or the bindstone: the types the `0x1E` chunk holds
/// (`0x301`, `0x303..=0x309`), never `0x1D` object records.
pub fn is_monument_type(id: u16) -> bool {
    sf_game::rts::objects::special_kind(id)
}

/// Chunk 2016's English rows: the first non-empty `String` per `ID` (`docs/FORMATS.md` §4).
fn text_rows(database: &sf_data::Database) -> BTreeMap<u16, String> {
    let mut out = BTreeMap::new();
    let Some(table) = database.text_table() else {
        return out;
    };
    for record in table.iter() {
        let (Some(id), Some(text)) = (record.u16("TextID"), record.string_display("Content"))
        else {
            continue;
        };
        if record.u8("LanguageID").unwrap_or(1) != 1 || text.is_empty() {
            continue;
        }
        out.entry(id).or_insert(text);
    }
    out
}

/// Chunk 2022's race names by race byte, through the text rows.
fn race_names(database: &sf_data::Database, texts: &BTreeMap<u16, String>) -> BTreeMap<u8, String> {
    let mut out = BTreeMap::new();
    let Some(table) = database.table(2022) else {
        return out;
    };
    for record in table.iter() {
        let Some(race) = record.u8("CreoID") else {
            continue;
        };
        let name = record
            .u16("StringID")
            .and_then(|id| texts.get(&id).cloned())
            .unwrap_or_default();
        out.insert(race, crate::catalog::kinds::plain_race_name(&name));
    }
    out
}

/// Every family the records of which this module reads from one map, for a test's count line.
pub fn families_with_records(map: &MapDocument) -> BTreeSet<Family> {
    let mut out = BTreeSet::new();
    for family in OWNED_FAMILIES {
        let Some(id) = family.chunk_id() else {
            continue;
        };
        if map.chunks_with(id).into_iter().next().is_some() {
            out.insert(family);
        }
    }
    out
}

/// The sample map the placement tests build (a v3 container with a small tile layer and height
/// rows): exposed to the sibling modules' tests so the fixture lives in one place.
#[cfg(test)]
pub(crate) mod tests_support {
    /// The 8 × 8 sample map with no placement chunks.
    pub(crate) fn sample_map() -> Vec<u8> {
        super::tests::sample_map(&[])
    }

    pub(crate) fn sample_map_with(extra: &[(u32, u16, Vec<u8>)]) -> Vec<u8> {
        super::tests::sample_map(extra)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A v3 map: an 8 × 8 tile layer, eight height rows, and the given extra chunks.
    pub(crate) fn sample_map(extra: &[(u32, u16, Vec<u8>)]) -> Vec<u8> {
        let side: u16 = 8;
        let mut tile_payload = Vec::new();
        tile_payload.extend_from_slice(&side.to_le_bytes());
        tile_payload.push(0);
        for i in 0..usize::from(side) * usize::from(side) {
            tile_payload.push(u8::try_from(i % 3).unwrap());
        }
        let mut chunks: Vec<(u32, u16, Vec<u8>)> = vec![(0x2, 6, tile_payload)];
        for row in 0..side {
            let mut payload = Vec::new();
            for x in 0..side {
                payload.extend_from_slice(&(100u16 + x).to_le_bytes());
            }
            chunks.push(((u32::from(row) << 16) | 6, 1, payload));
        }
        chunks.extend_from_slice(extra);
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&u32::try_from(chunks.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for (id, version, payload) in chunks {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&payload);
        }
        out
    }

    /// One chunk 0xC v5 record: `{x, y, angle, unit, u32, owner, byte}`.
    fn unit_payload(records: &[(u16, u16, u16, u16, u32, u8, u8)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (x, y, angle, unit, word, owner, byte) in records {
            for word in [*x, *y, *angle, *unit] {
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(&word.to_le_bytes());
            out.extend_from_slice(&[*owner, *byte]);
        }
        out
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(tag);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn open_at(dir: &std::path::Path, name: &str, bytes: Vec<u8>) -> OpenMap {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("write");
        OpenMap::open(&path).expect("the sample map opens")
    }

    /// Every chunk of a map file, as `(id word, version, payload)`.
    fn chunks_of(path: &std::path::Path) -> Vec<(u32, u16, Vec<u8>)> {
        let doc = MapDocument::load(path).expect("re-reads");
        doc.chunks
            .iter()
            .map(|c| (c.id, c.version, c.payload.clone()))
            .collect()
    }

    #[test]
    fn placing_a_unit_saves_and_reloads_with_the_other_chunks_unchanged() {
        let dir = temp_dir("openforce-place-unit");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        assert_eq!(place.count(Family::Unit), 0);
        assert!(place.family_note(Family::Unit).is_none());
        let pick = Pick::new(Family::Unit, 300, "Test unit");
        assert!(place.place_pick(&mut map, &pick, (3, 4)));
        assert_eq!(place.count(Family::Unit), 1);
        assert_eq!(place.selection, Selection::Unit(0));
        assert_eq!(place.cell_of(&map, place.selection), Some((3, 4)));
        assert!(map.is_dirty(), "the map owes the new chunk");
        assert_eq!(map.placement_chunks().len(), 1);
        assert_eq!(map.placement_chunks()[0].id(), u32::from(0xCu16));
        let out = dir.join("eight-unit.map");
        let report = map.save_to(&out).expect("the save writes");
        assert_eq!(report.placements, 1);
        // The unit re-reads where it was placed.
        let reread = OpenMap::open(&out).expect("the written map re-reads");
        let mut again = PlaceState::new();
        again.load(&reread);
        assert_eq!(again.count(Family::Unit), 1);
        assert_eq!(again.cell_of(&reread, Selection::Unit(0)), Some((3, 4)));
        let record = again.units[0];
        assert_eq!((record.unit, record.word4, record.owner_clan), (300, 0, 0));
        // Nothing else in the file moved: every chunk but 0xC is byte for byte the source's.
        let before = chunks_of(&dir.join("eight.map"));
        let after = chunks_of(&out);
        let others = |chunks: &[(u32, u16, Vec<u8>)]| -> Vec<(u32, u16, Vec<u8>)> {
            chunks
                .iter()
                .filter(|(id, _, _)| id & 0xFFFF != 0xC)
                .cloned()
                .collect()
        };
        assert_eq!(others(&after), others(&before));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_map_with_units_keeps_its_own_chunk_version_and_fields() {
        let dir = temp_dir("openforce-place-keep-version");
        let payload = unit_payload(&[(1, 2, 0, 500, 0, 3, 1)]);
        let mut map = open_at(&dir, "v5.map", sample_map(&[(0xC, 5, payload)]));
        let mut place = PlaceState::new();
        place.load(&map);
        assert_eq!(place.count(Family::Unit), 1);
        assert_eq!(place.version_of(Family::Unit), 5);
        // A new record's +13 byte is stored on a v5 chunk.
        assert!(place.place_pick(&mut map, &Pick::new(Family::Unit, 7, "Seven"), (5, 5)));
        assert_eq!(place.units.len(), 2);
        assert_eq!(place.units[1].byte13, Some(0));
        let out = dir.join("v5-new.map");
        map.save_to(&out).expect("saves");
        let reread = OpenMap::open(&out).expect("re-reads");
        let mut again = PlaceState::new();
        again.load(&reread);
        assert_eq!(again.units.len(), 2);
        assert_eq!(again.units[0].unit, 500, "the map's own record is first");
        assert_eq!(again.units[0].owner_clan, 3);
        assert_eq!(again.units[1].unit, 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_monument_type_is_refused_as_an_object_and_placed_as_a_monument() {
        let dir = temp_dir("openforce-place-monument-family");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        let as_object = Pick::new(Family::Object, 0x303, "Human Monument");
        assert!(!place.place_pick(&mut map, &as_object, (2, 2)));
        assert_eq!(place.count(Family::Object), 0);
        assert!(
            place
                .status
                .as_deref()
                .is_some_and(|s| s.contains("Monuments family")),
            "the refusal names the family: {:?}",
            place.status
        );
        let as_monument = Pick::new(Family::Monument, 0x303, "Human Monument");
        assert!(place.place_pick(&mut map, &as_monument, (2, 2)));
        assert_eq!(place.count(Family::Monument), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotate_move_and_duplicate_round_trip_through_the_file() {
        let dir = temp_dir("openforce-place-round-trip");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        place.place_pick(&mut map, &Pick::new(Family::Object, 42, "Chest"), (2, 2));
        assert_eq!(place.selection, Selection::Object(0));
        assert!(place.set_selected_angle(&mut map, 90));
        assert_eq!(place.angle_of(&map, Selection::Object(0)), Some(90));
        assert!(place.move_selected(&mut map, (6, 3)));
        assert_eq!(place.cell_of(&map, Selection::Object(0)), Some((6, 3)));
        assert!(place.duplicate_selected(&mut map));
        assert_eq!(place.count(Family::Object), 2);
        assert_eq!(place.cell_of(&map, Selection::Object(1)), Some((7, 3)));
        // A full turn is its own value.
        assert!(place.set_selected_angle(&mut map, 0));
        let out = dir.join("objects.map");
        map.save_to(&out).expect("saves");
        let reread = OpenMap::open(&out).expect("re-reads");
        let mut again = PlaceState::new();
        again.load(&reread);
        assert_eq!(again.count(Family::Object), 2);
        let first = again.objects[0];
        assert_eq!((first.x, first.y, first.object, first.pos), (6, 3, 42, 90));
        let second = again.objects[1];
        assert_eq!((second.x, second.y, second.pos), (7, 3, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Kitbashing (EDITOR-PLACE-06): pieces on neighbouring cells at their own angles are all
    /// kept and come back from a save as placed; a second record on an occupied anchor cell is
    /// refused (the game would drop it), also across families; a nudge moves a cell and a turn is
    /// a whole degree.
    #[test]
    fn kitbash_overlapping_pieces_round_trip_and_the_anchor_rule_holds() {
        let dir = temp_dir("openforce-place-kitbash");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        // Two wall pieces and a rock one cell apart, each at its own angle.
        let pieces = [
            (0x180_u16, (3_u16, 3_u16), 0_u16),
            (0x181, (4, 3), 37),
            (0x182, (4, 4), 301),
        ];
        for (id, cell, angle) in pieces {
            let pick = Pick::with_angle(Family::Object, id, "piece", angle);
            assert!(
                place.place_pick(&mut map, &pick, cell),
                "{cell:?}: {:?}",
                place.status
            );
        }
        // The same anchor cell is the one overlap the game cannot hold, with the toggle on too.
        place.allow_overlap = true;
        assert!(!place.place_pick(&mut map, &Pick::new(Family::Object, 0x183, "x"), (4, 3)));
        assert!(!place.place_pick(&mut map, &Pick::new(Family::Monument, 0x301, "m"), (3, 3)));
        assert_eq!(place.count(Family::Object), 3);
        // A nudge is one cell; the turn is any whole degree.
        place.select_at(&map, (4, 4));
        assert!(place.nudge_selected(&mut map, 1, 0));
        assert_eq!(place.cell_of(&map, Selection::Object(2)), Some((5, 4)));
        // A nudge onto an occupied anchor cell is refused like a placement.
        assert!(!place.nudge_selected(&mut map, -1, -1));
        assert_eq!(place.cell_of(&map, Selection::Object(2)), Some((5, 4)));
        place.select_at(&map, (3, 3));
        assert!(place.rotate_selected(&mut map, 1));
        assert_eq!(place.angle_of(&map, Selection::Object(0)), Some(1));
        let out = dir.join("kit.map");
        map.save_to(&out).expect("saves");
        let reread = OpenMap::open(&out).expect("re-reads");
        let mut again = PlaceState::new();
        again.load(&reread);
        let kept: Vec<_> = again
            .objects
            .iter()
            .map(|o| (o.object, o.x, o.y, o.pos))
            .collect();
        assert_eq!(kept.len(), 3, "nothing was merged or dropped: {kept:?}");
        assert!(kept.contains(&(0x180, 3, 3, 1)));
        assert!(kept.contains(&(0x181, 4, 3, 37)));
        assert!(kept.contains(&(0x182, 5, 4, 301)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_scripted_nudge_overflow_is_refused_without_a_panic() {
        let dir = temp_dir("openforce-place-nudge-overflow");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        assert!(place.place_pick(&mut map, &Pick::new(Family::Object, 0x180, "rock"), (3, 3)));
        assert!(!place.nudge_selected(&mut map, i32::MAX, 0));
        assert!(place
            .status
            .as_deref()
            .unwrap_or("")
            .contains("leave the map"));
        assert_eq!(place.cell_of(&map, Selection::Object(0)), Some((3, 3)));
        assert!(!place.nudge_selected(&mut map, 0, i32::MIN));
        assert_eq!(place.cell_of(&map, Selection::Object(0)), Some((3, 3)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_uses_the_same_placement_rule_as_place_and_move() {
        let dir = temp_dir("openforce-place-duplicate-rule");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);

        let building = Pick::new(Family::Building, 5, "Sawmill");
        assert!(place.place_pick(&mut map, &building, (3, 3)));
        assert!(place.place_pick(&mut map, &building, (4, 3)));
        place.select_at(&map, (3, 3));
        assert!(!place.place_pick(&mut map, &building, (4, 3)));
        assert!(!place.move_selected(&mut map, (4, 3)));
        assert!(!place.duplicate_selected(&mut map));
        assert_eq!(map.start_buildings().len(), 2);

        let unit = Pick::new(Family::Unit, 300, "unit");
        assert!(place.place_pick(&mut map, &unit, (2, 2)));
        assert!(place.place_pick(&mut map, &unit, (3, 2)));
        place.select_at(&map, (2, 2));
        assert!(!place.place_pick(&mut map, &unit, (3, 2)));
        assert!(!place.move_selected(&mut map, (3, 2)));
        assert!(!place.duplicate_selected(&mut map));
        assert_eq!(place.count(Family::Unit), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-48: the placement clipboard. Ctrl+C copies the selection with its group (cells
    /// relative to the set's smallest cell), Ctrl+V pastes it at a cell as one undo step,
    /// judged by the same placement rule, and the clipboard survives a map change.
    #[test]
    fn the_clipboard_copies_and_pastes_a_selection() {
        let dir = temp_dir("openforce-place-clipboard");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);

        let building = Pick::new(Family::Building, 5, "Sawmill");
        assert!(place.place_pick(&mut map, &building, (2, 2)));
        let unit = Pick::new(Family::Unit, 300, "unit");
        assert!(place.place_pick(&mut map, &unit, (3, 3)));

        // Select the building, add the unit to the group, copy: two records, relative cells.
        place.select_at(&map, (2, 2));
        place.group.push(place.pick(&map, (3, 3), 0));
        place.copy_selection(&map);
        assert_eq!(place.clipboard.len(), 2, "both records copied");
        assert_eq!(
            (place.clipboard[0].dx, place.clipboard[0].dy),
            (0, 0),
            "the origin is the set's smallest cell"
        );

        // Paste at (5, 5): the building lands there, the unit keeps its offset (6, 6).
        assert!(place.paste_clipboard(&mut map, (5, 5)));
        assert_eq!(
            map.start_buildings().len(),
            2,
            "the pasted building is a record"
        );
        assert_eq!(place.count(Family::Unit), 2);
        let buildings = map.start_buildings().records();
        assert_eq!(
            buildings.iter().map(|b| (b.x, b.y)).collect::<Vec<_>>(),
            vec![(2, 2), (5, 5)]
        );
        assert_eq!(
            place.units.iter().map(|u| (u.x, u.y)).collect::<Vec<_>>(),
            vec![(3, 3), (6, 6)]
        );
        // Every field of the pasted records matches the copied ones, except the cell the
        // paste chose.
        let expect_pasted =
            |clipboard: &ClipRecord, cell: (u16, u16), what: &str| match &clipboard.record {
                ClipData::Building(source) => {
                    let mut expected = *source;
                    expected.x = cell.0;
                    expected.y = cell.1;
                    let pasted = map
                        .start_buildings()
                        .records()
                        .iter()
                        .find(|b| (b.x, b.y) == cell)
                        .unwrap_or_else(|| panic!("the pasted building is there ({what})"));
                    assert_eq!(pasted, &expected, "{what}");
                }
                ClipData::Unit(source) => {
                    let mut expected = *source;
                    expected.x = cell.0;
                    expected.y = cell.1;
                    let pasted = place
                        .units
                        .iter()
                        .find(|u| (u.x, u.y) == cell)
                        .unwrap_or_else(|| panic!("the pasted unit is there ({what})"));
                    assert_eq!(pasted, &expected, "{what}");
                }
                other => panic!("unexpected clipboard record ({what}): {other:?}"),
            };
        expect_pasted(
            &place.clipboard[0],
            (5, 5),
            "the pasted building keeps every field but its cell",
        );
        expect_pasted(
            &place.clipboard[1],
            (6, 6),
            "the pasted unit keeps every field but its cell",
        );
        assert_eq!(
            place.selection,
            place.pick(&map, (5, 5), 0),
            "the pasted set is selected"
        );
        assert_eq!(
            place.group.len(),
            1,
            "the unit is the group's second record"
        );

        // The paste was one undo step; undo takes both records back and redo brings them back.
        assert!(place.undo(&mut map));
        assert_eq!(map.start_buildings().len(), 1);
        assert_eq!(place.count(Family::Unit), 1);
        assert!(place.redo(&mut map));
        assert_eq!(map.start_buildings().len(), 2);
        assert_eq!(place.count(Family::Unit), 2);

        // The same placement rule refuses: the copied pair pasted over itself would put the
        // unit on the pasted unit.
        let blocked_at = (6, 6);
        assert!(
            !place.paste_clipboard(&mut map, blocked_at),
            "a paste onto an occupied cell is refused whole"
        );
        assert_eq!(
            map.start_buildings().len(),
            2,
            "the refused paste wrote nothing"
        );
        assert_eq!(place.count(Family::Unit), 2);

        // The clipboard survives a map change: a second map takes the paste.
        let mut map2 = open_at(&dir, "eight2.map", sample_map(&[]));
        let mut place2 = PlaceState::new();
        place2.load(&map2);
        place2.clipboard = place.clipboard.clone();
        assert!(place2.paste_clipboard(&mut map2, (1, 1)));
        assert_eq!(map2.start_buildings().len(), 1);
        assert_eq!(place2.count(Family::Unit), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-23: an armed cell pick ends on its own terms - a click with the pointer on the
    /// map delivers the cell, and Esc cancels it even with the pointer off the map, so a
    /// later click is never swallowed.
    #[test]
    fn an_armed_cell_pick_delivers_a_cell_and_esc_cancels_it() {
        let dir = temp_dir("openforce-place-cell-pick");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        let ctx = egui::Context::default();
        let key = |key: egui::Key| egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..egui::RawInput::default()
        };
        let click_at = |x: f32, y: f32| egui::RawInput {
            events: vec![egui::Event::PointerButton {
                pos: egui::pos2(x, y),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            }],
            ..egui::RawInput::default()
        };

        // Esc cancels with the pointer off the map (no hover): the arm is gone.
        place.cell_pick = true;
        place.hover = None;
        let mut output = ctx.run_ui(key(egui::Key::Escape), |ui| {
            crate::place::handle_input(ui.ctx(), &mut place, &mut map);
        });
        output.textures_delta.clear();
        assert!(!place.cell_pick, "Esc cancelled the pick off the map");
        assert!(place.take_picked_cell().is_none(), "no cell delivered");

        // A click on the map delivers the cell and places nothing.
        place.cell_pick = true;
        place.hover = Some((7, 3));
        let mut output = ctx.run_ui(click_at(100.0, 100.0), |ui| {
            crate::place::handle_input(ui.ctx(), &mut place, &mut map);
        });
        output.textures_delta.clear();
        assert!(!place.cell_pick);
        assert_eq!(place.take_picked_cell(), Some((7, 3)));
        assert_eq!(place.count(Family::Unit), 0, "nothing was placed");

        // The delivered pick is spent: a later click selects as usual.
        place.hover = Some((2, 2));
        let mut output = ctx.run_ui(click_at(100.0, 100.0), |ui| {
            crate::place::handle_input(ui.ctx(), &mut place, &mut map);
        });
        output.textures_delta.clear();
        assert!(
            place.take_picked_cell().is_none(),
            "nothing left to deliver"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Allow overlap lifts the building-over-building refusal and only that one.
    #[test]
    fn kitbash_allow_overlap_lifts_the_building_overlap_check() {
        let dir = temp_dir("openforce-place-kitbash-building");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        let pick = Pick::new(Family::Building, 5, "Sawmill");
        assert!(place.place_pick(&mut map, &pick, (3, 3)));
        // No footprint data in the synthetic map: the anchor is the footprint.
        assert!(
            !place.place_pick(&mut map, &pick, (3, 3)),
            "refused while off"
        );
        place.allow_overlap = true;
        assert!(
            place.place_pick(&mut map, &pick, (3, 3)),
            "{:?}",
            place.status
        );
        assert_eq!(map.start_buildings().len(), 2);
        // The rim check is not an overlap check.
        assert!(!place.place_pick(&mut map, &pick, (0, 0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_and_redo_restore_the_records_and_the_building_list() {
        let dir = temp_dir("openforce-place-undo");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        place.place_pick(&mut map, &Pick::new(Family::Building, 5, "Sawmill"), (1, 1));
        place.place_pick(&mut map, &Pick::new(Family::Unit, 9, "Nine"), (2, 2));
        assert_eq!(map.start_buildings().len(), 1);
        assert_eq!(place.count(Family::Unit), 1);
        let steps = place.steps.take();
        assert_eq!(steps.len(), 2, "one placement, one step");
        for step in &steps {
            assert_eq!(step.owner(), crate::ui::history::Owner::MapPlacements);
            assert!(step.name().contains("placed"), "{}", step.name());
        }
        assert!(place.can_undo());
        assert!(place.undo(&mut map), "the unit goes");
        assert!(place.steps.take().is_empty(), "an undo is not a new step");
        assert_eq!(place.count(Family::Unit), 0);
        assert_eq!(map.start_buildings().len(), 1);
        assert!(place.undo(&mut map), "the building goes");
        assert_eq!(map.start_buildings().len(), 0);
        assert!(!place.can_undo());
        assert!(place.redo(&mut map));
        assert!(place.redo(&mut map));
        assert_eq!(map.start_buildings().len(), 1);
        assert_eq!(place.count(Family::Unit), 1);
        assert!(!place.redo(&mut map));
        // A new edit drops the redo stack.
        place.undo(&mut map);
        place.place_pick(&mut map, &Pick::new(Family::Unit, 10, "Ten"), (4, 4));
        assert!(!place.can_redo());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A starting building's owner and level are edited in place from the left bar (the terrain
    /// panel's start-buildings editor is retired): the record's words change, the map's `0xB`
    /// chunk follows, and the placement history undoes it.
    #[test]
    fn a_selected_buildings_owner_and_level_are_editable_and_undo() {
        let dir = temp_dir("openforce-place-building-owner");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        place.place_pick(&mut map, &Pick::new(Family::Building, 5, "Sawmill"), (2, 2));
        let index = match place.selection {
            Selection::Building(index) => index,
            other => panic!("a building should be selected, not {other:?}"),
        };
        assert!(place.set_selected_owner(&mut map, 3));
        assert!(place.set_selected_level(&mut map, 4));
        let record = map
            .start_buildings()
            .records()
            .get(index)
            .copied()
            .expect("the record");
        assert_eq!((record.owner, record.level), (3, 4));
        assert!(!place.set_selected_owner(&mut map, 3), "no change, no edit");
        assert!(place.undo(&mut map));
        let undone = map
            .start_buildings()
            .records()
            .get(index)
            .copied()
            .expect("the record");
        assert_eq!(
            (undone.owner, undone.level),
            (3, 1),
            "the level edit undoes, the owner stays"
        );
        assert!(place.undo(&mut map));
        assert_eq!(
            map.start_buildings().records().get(index).map(|r| r.owner),
            Some(0),
            "the owner edit undoes too"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_held_type_is_placed_at_the_angle_it_was_turned_to() {
        let dir = temp_dir("openforce-place-held-angle");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        place.held = Some(Pick::new(Family::Object, 5, "Rock"));
        assert!(place.rotate_held(90));
        assert_eq!(place.held.as_ref().map(|pick| pick.angle), Some(90));
        assert!(place.place(&mut map, (2, 2)));
        assert_eq!(place.angle_of(&map, Selection::Object(0)), Some(90));
        // A full turn wraps.
        assert!(place.rotate_held(300));
        assert_eq!(place.held.as_ref().map(|pick| pick.angle), Some(30));
        // A start point has no angle to turn before placement either.
        place.held = Some(Pick::new(Family::StartPoint, 0, "Point"));
        assert!(!place.rotate_held(15));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The pointer's two gestures headless: a press selects, and a held button drags the selected
    /// record to the cell under the cursor (the shell passes the cell the viewport's picker found).
    #[test]
    fn a_press_selects_and_a_held_button_drags_the_record() {
        let dir = temp_dir("openforce-place-drag");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        place.place_pick(&mut map, &Pick::new(Family::Object, 5, "Rock"), (2, 2));
        place.selection = Selection::None;
        let ctx = egui::Context::default();
        let button = |pressed: bool| egui::Event::PointerButton {
            pos: egui::pos2(100.0, 100.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let mut press = egui::RawInput::default();
        press.events.push(button(true));
        place.hover = Some((2, 2));
        let mut output = ctx.run_ui(press, |ui| {
            crate::place::handle_input(ui.ctx(), &mut place, &mut map);
        });
        output.textures_delta.clear();
        assert_eq!(
            place.selection,
            Selection::Object(0),
            "the press selected it"
        );
        // The second frame: the button is still down and the pointer is over another cell.
        let mut held = egui::RawInput::default();
        held.events
            .push(egui::Event::PointerMoved(egui::pos2(120.0, 110.0)));
        place.hover = Some((5, 5));
        let mut output = ctx.run_ui(held, |ui| {
            crate::place::handle_input(ui.ctx(), &mut place, &mut map);
        });
        output.textures_delta.clear();
        assert_eq!(
            place.cell_of(&map, Selection::Object(0)),
            Some((5, 5)),
            "the held button dragged it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-27: while a text field has the keyboard, Esc, Del, Ctrl+D and Tab do not touch the
    /// placement records or the held type; with no field focused the same keys act.
    #[test]
    fn placement_keys_wait_for_a_focused_field() {
        let dir = temp_dir("openforce-place-typing");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        assert!(place.place_pick(&mut map, &Pick::new(Family::Object, 5, "Rock"), (2, 2)));
        place.selection = Selection::Object(0);
        place.held = Some(Pick::new(Family::Object, 5, "Rock"));
        place.hover = Some((2, 2));

        let ctx = egui::Context::default();
        let id = egui::Id::unique("place-typing-field");
        let mut text = String::new();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let mut first = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(screen),
                ..egui::RawInput::default()
            },
            |ctx| {
                ctx.root_ui(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut text).id(id));
                    ui.memory_mut(|memory| memory.request_focus(id));
                });
            },
        );
        first.textures_delta.clear();
        crate::ui::shortcuts::record_focus(&ctx);
        let key = |key: egui::Key, modifiers: egui::Modifiers| egui::RawInput {
            screen_rect: Some(screen),
            events: vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..egui::RawInput::default()
        };
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        for (key_code, modifiers) in [
            (egui::Key::Delete, egui::Modifiers::NONE),
            (egui::Key::D, ctrl),
            (egui::Key::Tab, egui::Modifiers::NONE),
            (egui::Key::Escape, egui::Modifiers::NONE),
            (egui::Key::ArrowRight, egui::Modifiers::NONE),
        ] {
            let mut edited = false;
            let mut output = ctx.run_pass(key(key_code, modifiers), |ctx| {
                ctx.root_ui(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut text).id(id));
                    edited = crate::place::handle_input(ui.ctx(), &mut place, &mut map);
                });
            });
            output.textures_delta.clear();
            assert!(!edited, "{key_code:?} must not edit while typing");
            assert_eq!(
                place.count(Family::Object),
                1,
                "{key_code:?} deleted or copied"
            );
            assert_eq!(place.selection, Selection::Object(0), "{key_code:?}");
            assert!(place.held.is_some(), "{key_code:?} let go of the held type");
        }

        // Without a focused field, Del deletes the selected record.
        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(key(egui::Key::Delete, egui::Modifiers::NONE), |ctx| {
            ctx.root_ui(|ui| {
                crate::place::handle_input(ui.ctx(), &mut place, &mut map);
            });
        });
        output.textures_delta.clear();
        assert_eq!(
            place.count(Family::Object),
            0,
            "delete works when not typing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An edit re-encodes only the family it touched, and returning a family's records to the
    /// file's own bytes drops its chunk edit again (so a save writes nothing for it).
    #[test]
    fn an_edit_pays_only_for_its_own_family() {
        let dir = temp_dir("openforce-place-per-family");
        // A map with one unit (angle 0) and one object: two placement chunks to begin with.
        let mut object = Vec::new();
        for word in [4u16, 4, 42] {
            object.extend_from_slice(&word.to_le_bytes());
        }
        object.extend_from_slice(&0u16.to_le_bytes());
        let payload = unit_payload(&[(1, 1, 0, 500, 0, 0, 0)]);
        let mut map = open_at(
            &dir,
            "two-families.map",
            sample_map(&[(0xC, 5, payload), (0x1D, 3, object)]),
        );
        let mut place = PlaceState::new();
        place.load(&map);
        assert_eq!(place.count(Family::Unit), 1);
        assert_eq!(place.count(Family::Object), 1);
        place.select_at(&map, (1, 1));
        assert_eq!(place.selection, Selection::Unit(0));
        // Turn the unit: one edit, the unit's chunk, and the object chunk stays as the file has it.
        assert!(place.set_selected_angle(&mut map, 90));
        assert_eq!(map.placement_chunks().len(), 1);
        assert_eq!(map.placement_chunks()[0].id(), u32::from(0xCu16));
        // Back to 0: the payload is the file's again, so the edit is dropped.
        assert!(place.set_selected_angle(&mut map, 0));
        assert!(map.placement_chunks().is_empty(), "no chunk owes a write");
        // Moving it again brings the edit back without touching the objects.
        assert!(place.move_selected(&mut map, (5, 5)));
        assert_eq!(map.placement_chunks().len(), 1);
        assert_eq!(map.placement_chunks()[0].id(), u32::from(0xCu16));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A typed start-point name the database has no row for gets one written into the project
    /// mod's `data/2016.json` (the campaign editor's writer), and the record stores its id —
    /// the second placement of the same name reuses the row (MAP-01-P2).
    #[test]
    fn placing_a_refused_object_type_says_the_loader_will_not_place_it() {
        let dir = temp_dir("openforce-place-refused-object");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        // 0x10 sits in the range the map loader refuses (MAP-01-T1).
        assert!(place.place_pick(&mut map, &Pick::new(Family::Object, 0x10, "Dummy"), (2, 2)));
        let line = place.status.clone().unwrap_or_default();
        assert!(
            line.contains("map loader does not place"),
            "no warning in {line:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_start_point_name_creates_a_text_row() {
        let (Ok(install), Some(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var_os("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
            return;
        };
        let install = std::path::PathBuf::from(install);
        if !install.join("data").join("GameData.cff").is_file() {
            eprintln!("skipped: no GameData.cff under the install");
            return;
        }
        let dir = temp_dir("openforce-place-new-text");
        let mod_dir = dir.join("mod");
        std::fs::create_dir_all(&mod_dir).expect("mod dir");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.set_install(Some(&install), Some(&mod_dir));
        place.load(&map);
        assert!(place.has_database(), "the install's database loads");
        let name = "Openforce test start point".to_string();
        assert!(
            place.text_id_of(&name).is_none(),
            "the fixture name is not a shipped text"
        );
        place.new_start_name = name.clone();
        assert!(place.place_pick(
            &mut map,
            &Pick::new(Family::StartPoint, 0, "Start point"),
            (2, 5)
        ));
        let id = place.start_name_id(0).expect("the record");
        assert_ne!(id, 0, "the record names the new text row");
        let id = u16::try_from(id).expect("a text id");
        assert_eq!(place.text_of_id(id).as_deref(), Some(name.as_str()));
        assert_eq!(place.text_id_of(&name), Some(id));
        let overlay = mod_dir.join("data").join("2016.json");
        assert!(overlay.is_file(), "{} was not written", overlay.display());
        let text = std::fs::read_to_string(&overlay).expect("reads");
        assert!(
            text.contains(&name),
            "the overlay does not carry the name: {text}"
        );
        // The same name again reuses the row: no second id, no second write.
        place.new_start_name = name.clone();
        assert!(place.place_pick(
            &mut map,
            &Pick::new(Family::StartPoint, 0, "Start point"),
            (3, 5)
        ));
        assert_eq!(place.start_name_id(1), Some(u32::from(id)));
        assert_eq!(
            place.status.as_deref().map(str::to_string),
            Some("placed Start point at (3, 5)".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = corpus;
    }

    #[test]
    fn a_start_point_stores_its_name_id_and_says_when_it_has_none() {
        let dir = temp_dir("openforce-place-start");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        // No catalogue: a typed name has no text id, and the record stays unnamed.
        place.new_start_name = "North gate".to_string();
        assert!(place.place_pick(
            &mut map,
            &Pick::new(Family::StartPoint, 0, "Start point"),
            (2, 5)
        ));
        assert_eq!(place.start_name_id(0), Some(0));
        assert!(place
            .status
            .as_deref()
            .is_some_and(|line| line.contains("stays unnamed")));
        let out = dir.join("start.map");
        map.save_to(&out).expect("saves");
        let reread = OpenMap::open(&out).expect("re-reads");
        let mut again = PlaceState::new();
        again.load(&reread);
        assert_eq!(again.count(Family::StartPoint), 1);
        assert_eq!(
            (again.start_points[0].word0, again.start_points[0].word2),
            (2, 5)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotation_is_offered_where_stored_and_never_a_size() {
        assert!(Rotation::of(Family::Unit).rotation);
        assert!(Rotation::of(Family::Object).rotation);
        assert!(Rotation::of(Family::Building).rotation);
        assert!(Rotation::of(Family::Monument).rotation);
        assert!(Rotation::of(Family::Portal).rotation);
        assert!(!Rotation::of(Family::StartPoint).rotation);
        for family in Family::ALL {
            assert!(!Rotation::of(family).size, "{family:?} has no size field");
        }
        let dir = temp_dir("openforce-place-size");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        place.place_pick(&mut map, &Pick::new(Family::StartPoint, 0, "Point"), (1, 1));
        let note = place.sizing_note();
        assert!(note.contains("no stored size"), "{note}");
        assert!(!place.rotate_selected(&mut map, 15), "no angle to turn");
        assert!(place
            .status
            .as_deref()
            .is_some_and(|line| line.contains("no stored rotation")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_click_selects_the_nearest_record_and_tab_cycles_the_cell() {
        let dir = temp_dir("openforce-place-select");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        place.place_pick(&mut map, &Pick::new(Family::Object, 11, "Rock"), (3, 3));
        place.place_pick(&mut map, &Pick::new(Family::Unit, 12, "Twelve"), (3, 3));
        assert_eq!(place.select_at(&map, (3, 3)), Selection::Unit(0));
        let all = place.records_at(&map, (3, 3));
        assert_eq!(all.len(), 2);
        place.select_at(&map, (3, 3));
        let next = place.cycle_at(&map, (3, 3));
        assert_ne!(next, place.records_at(&map, (3, 3))[0]);
        assert_eq!(place.select_at(&map, (7, 7)), Selection::None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_scene_signature_changes_for_a_place_and_not_for_a_move() {
        let dir = temp_dir("openforce-place-signature");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        place.place_pick(&mut map, &Pick::new(Family::Unit, 4, "Four"), (1, 1));
        let after_place = (place.scene_signature(), place.epoch());
        assert!(place.move_selected(&mut map, (5, 5)));
        assert!(place.rotate_selected(&mut map, 30));
        assert_eq!(
            (place.scene_signature(), place.epoch()),
            after_place,
            "a drag or a turn must not rebuild the scene"
        );
        place.place_pick(&mut map, &Pick::new(Family::Unit, 4, "Four"), (2, 2));
        assert_ne!(place.epoch(), after_place.1, "a place does rebuild");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Favourites keep their order, unstar the same type, and survive a map re-read; a dragged type
    /// is held (so the ghost shows) and a drop places exactly one record and lets go (UX-15).
    #[test]
    fn the_favourites_and_a_drag_place_once() {
        let dir = temp_dir("openforce-place-favourites");
        let mut map = open_at(&dir, "eight.map", sample_map(&[]));
        let mut place = PlaceState::new();
        place.load(&map);
        assert!(!place.is_favourite(Family::Building, 5));
        assert!(place.toggle_favourite(Family::Building, 5));
        assert!(place.is_favourite(Family::Building, 5));
        assert!(place.toggle_favourite(Family::Unit, 7));
        assert_eq!(
            place.favourites,
            vec![(Family::Building, 5), (Family::Unit, 7)],
            "the order the author starred them"
        );
        assert!(!place.toggle_favourite(Family::Building, 5));
        assert!(!place.is_favourite(Family::Building, 5));
        place.favourites.push((Family::Building, 5));
        place.load(&map);
        assert!(
            place.is_favourite(Family::Building, 5),
            "a map re-read keeps the favourites"
        );

        // A drag holds the type (the viewport's ghost follows) and the drop places one record.
        assert!(place.begin_drag(Family::Unit, 9));
        assert!(place.drag, "the drag armed the release-to-place gesture");
        assert_eq!(
            place.held.as_ref().map(|pick| (pick.family, pick.id)),
            Some((Family::Unit, 9))
        );
        let before = place.count(Family::Unit);
        assert!(place.drop_at(&mut map, (4, 4)));
        assert_eq!(place.count(Family::Unit), before + 1);
        assert!(place.held.is_none(), "a placed drop lets the type go");
        assert!(!place.drag, "the drop used the drag up");
        // A click's hold is not a drag: its release must not place a second record.
        place.hold_pick(Family::Unit, 9);
        assert!(!place.drag);
        // A refused drop keeps the type held, so the next click can try another cell.
        place.begin_drag(Family::Unit, 9);
        assert!(!place.drop_at(&mut map, (200, 200)), "outside the map");
        assert!(place.held.is_some(), "a refused drop keeps it held");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The corpus's placement records: every family's angle is a whole degree, and the units are
    /// all unrotated (MAP-01-P1).
    #[test]
    fn corpus_rotations_are_whole_degrees() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let dir = PathBuf::from(root).join("map");
        let mut maps = 0usize;
        let mut objects = 0usize;
        let mut units = 0usize;
        for folder in ["lan", "campaign", "campaign2", "campaign3"] {
            let Ok(entries) = std::fs::read_dir(dir.join(folder)) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "map") {
                    continue;
                }
                let Ok(map) = OpenMap::open(&path) else {
                    continue;
                };
                let mut place = PlaceState::new();
                place.load(&map);
                if place.count(Family::Object) == 0 && place.count(Family::Unit) == 0 {
                    continue;
                }
                maps += 1;
                for record in &place.objects {
                    assert!(
                        record.pos <= 359,
                        "{}: object angle {}",
                        path.display(),
                        record.pos
                    );
                    objects += 1;
                }
                for record in &place.monuments {
                    assert!(record.word6 <= 359);
                }
                for record in &place.portals {
                    assert!(record.word4 <= 359);
                }
                for record in &place.units {
                    assert_eq!(
                        record.word4,
                        0,
                        "{}: a placed unit is turned",
                        path.display()
                    );
                    units += 1;
                }
            }
        }
        if maps == 0 {
            eprintln!("skipped: no corpus map carries placement records");
            return;
        }
        println!(
            "{maps} map{}: {objects} object angle{}, {units} unit{}",
            crate::ui::widgets::plural_suffix(maps),
            crate::ui::widgets::plural_suffix(objects),
            crate::ui::widgets::plural_suffix(units)
        );
    }

    /// The corpus's unit records: the `+4` angle is 0 everywhere, and the `+8` u32 has the shape of
    /// a per-map counter (small values recur across maps) rather than an angle or a size
    /// (MAP-01-P1).
    #[test]
    fn corpus_unit_angle_is_zero_and_the_u32_is_a_counter() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let dir = PathBuf::from(root).join("map");
        let mut maps_with_units = 0usize;
        let mut seen: std::collections::BTreeMap<u32, usize> = std::collections::BTreeMap::new();
        let mut total = 0usize;
        for folder in ["lan", "campaign", "campaign2", "campaign3"] {
            let Ok(entries) = std::fs::read_dir(dir.join(folder)) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "map") {
                    continue;
                }
                let Ok(map) = OpenMap::open(&path) else {
                    continue;
                };
                let mut place = PlaceState::new();
                place.load(&map);
                if place.units.is_empty() {
                    continue;
                }
                maps_with_units += 1;
                let mut values = std::collections::BTreeSet::new();
                for record in &place.units {
                    assert_eq!(
                        record.word4,
                        0,
                        "{}: a unit carries an angle",
                        path.display()
                    );
                    let word = u32::from(record.word8) | (u32::from(record.word10) << 16);
                    if word != 0 {
                        values.insert(word);
                    }
                    total += 1;
                }
                for value in values {
                    *seen.entry(value).or_default() += 1;
                }
            }
        }
        if maps_with_units == 0 {
            eprintln!("skipped: no corpus map carries units");
            return;
        }
        // A per-map counter's small values recur in many maps; an angle or a size would not.
        let recurring = (1..=7u32)
            .filter(|value| seen.get(value).copied().unwrap_or(0) >= 5)
            .count();
        assert!(
            recurring >= 5,
            "only {recurring} of the values 1..=7 recur in five maps: {seen:?}"
        );
        println!(
            "{maps_with_units} map{}, {total} unit{}; values 1..=7 recur in {:?}",
            crate::ui::widgets::plural_suffix(maps_with_units),
            crate::ui::widgets::plural_suffix(total),
            (1..=7u32)
                .map(|value| seen.get(&value).copied().unwrap_or(0))
                .collect::<Vec<_>>()
        );
    }

    /// A start point's name word resolves in the text table (MAP-01-P2).
    #[test]
    fn corpus_a_start_point_name_resolves_in_the_text_table() {
        let (Some(corpus), Ok(install)) = (
            std::env::var_os("SPELLFORCE_CORPUS"),
            std::env::var("SPELLFORCE_INSTALL"),
        ) else {
            eprintln!("skipped: SPELLFORCE_CORPUS / SPELLFORCE_INSTALL absent");
            return;
        };
        let cff = std::path::Path::new(&install)
            .join("data")
            .join("GameData.cff");
        let Ok(database) = sf_data::Database::load(&cff) else {
            eprintln!("skipped: no GameData.cff");
            return;
        };
        let path = PathBuf::from(corpus)
            .join("map")
            .join("campaign")
            .join("000_Greyfell.map");
        let Ok(map) = OpenMap::open(&path) else {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let mut place = PlaceState::new();
        place.load(&map);
        assert!(
            place.count(Family::StartPoint) >= 2,
            "Greyfell names {} start point{}",
            place.count(Family::StartPoint),
            crate::ui::widgets::plural_suffix(place.count(Family::StartPoint))
        );
        let mut named = 0usize;
        for index in 0..place.count(Family::StartPoint) {
            let id = place.start_name_id(index).expect("a record");
            let Ok(id) = u16::try_from(id) else {
                continue;
            };
            if id == 0 {
                continue;
            }
            let text = database.text(id, 1);
            assert!(
                text.is_some(),
                "start point {index}'s name id {id} is not a text row"
            );
            named += 1;
        }
        assert!(
            named >= 2,
            "only {named} named start point{} resolved",
            crate::ui::widgets::plural_suffix(named)
        );
        println!(
            "Greyfell: {} named start point{}",
            named,
            crate::ui::widgets::plural_suffix(named)
        );
    }
}
