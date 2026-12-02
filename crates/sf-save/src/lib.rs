// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-save — retail savegame reading and writing, preservation-first (WP-14, brief WP-11).
//!
//! Layer 3 (reads `sf-io`'s containers and `sf-data`; the game/sim layers consume this).
//! The format contract is `docs/FORMATS.md` §5 and the writer rule §5.3: typed fields are
//! written from typed values, and every byte not covered by a typed field is copied
//! **verbatim** — a save loaded and saved without edits must come back byte-identical
//! apart from a documented, tested field set.
//!
//! This crate owns the readers and the preservation layer. It has three **typed writers**,
//! each proven by a whole-file, region-by-content contract on the retail corpus: a
//! character-save hero edit ([`SaveFile::write_with_hero`]), a map-save player-DB inventory
//! edit ([`SaveFile::write_with_inventory_equip`]) and a map-save save-info equipment-slot
//! edit ([`SaveFile::write_with_equipment_item`]). Everything else is a *re-seal* that
//! proves preservation.
//!
//! # Shape
//!
//! ```text
//! SaveFile::parse(bytes)          -> kind · chunks · typed views · coverage · raw
//!   .char_save()                  -> &CharSave   (hero block + item records)
//!   .map_info() / .map_name()     -> &MapInfo    (the 0x2F save-info view)
//!   .gd_state_view()              -> Option<&[u8; 49_152]> (the display export's raw bytes;
//!                                    None for a save that captured no frame)
//!   .display_export()             -> Option<DisplayExport> (the same bytes, typed as a frame,
//!                                    0×0 for "no frame")
//!   .gd_main_lanes()              -> Vec<GdMainLane> (0x1A/s0, one per map container)
//!   .gd_map_views()               -> Vec<GdMapView> (each lane with its map path and its
//!                                    unit-record count/cells — the two references the
//!                                    `Figure` bit is measured against)
//!   .gd_state_machines(id)        -> Option<R<GdStateMachineTable>> (the 0x1770 table of one
//!                                    map container: machines, states, transitions,
//!                                    conditions and actions)
//!   .player_db()                  -> Option<PlayerDb> (the 0x24-family InventoryEquip view)
//!   .variables()                  -> VariableCensus (every chunk occurrence in the tree,
//!                                    named or labelled unknown — D21c)
//!   .reseal()                     -> Vec<u8>    (byte-identical re-emit)
//!   .write_with_hero(&HeroPatch)  -> Vec<u8>    (typed edit + verbatim rest)
//!   .write_with_inventory_equip(&InventoryEquipEdit) -> Vec<u8>  (typed edit + verbatim rest)
//!   .write_with_equipment_item(&EquipmentEdit) -> Vec<u8>        (typed edit + verbatim rest)
//!   .coverage_report()            -> CoverageRow per chunk (typed vs unknown bytes)
//! census(root)                    -> SaveCensus (per-file rows, no panics, failures named)
//! ```
//!
//! # Coverage is a measurement, not a claim
//!
//! [`SaveFile::coverage`] is a **complete partition** of every projected chunk's decoded
//! payload: [`SpanKind::Typed`] where a typed field was decoded, [`SpanKind::Unknown`]
//! everywhere else. [`SaveFile::coverage_report`] re-checks the partition and reports
//! [`CoverageRow::exact`], so the acceptance's "unknown spans identical on 100% of files"
//! is something a test can assert rather than something a document can assert.
//!
//! # What is deliberately *not* decoded
//!
//! `docs/FORMATS.md` §5.2 lists the unknowns, and every one of them is carried here as raw
//! bytes with the reason attached: the 10-byte item-record sub-layout (`[RW]` refuted `A`
//! and `X` as fields), the hero block's `+0x00 = 100` and `+0x55/+0x59/+0x5B` triplet, and
//! the nested GD lanes (99.92% opaque by the rewrite's census). Nothing in this crate guesses
//! a field it has no evidence for.
//!
//! Two GD views landed in wave V, and neither claims a world: the `0x2F` block is typed as a
//! [`display_export::DisplayExport`] because the measurement says it is a downsampled frame
//! of the rendered scene, **not** state; and [`gd::GdMainLane`] reads the `0x1A` slot-0 cell
//! record `{u16 FlagBits, u16 Sector, u8 PathBits}`, naming only the six flag bits the
//! engine's own `GetFlag*` accessors read and reporting the eight further bits the corpus
//! sets as **unnamed**. `evidence/wave-v-11-raster.md` has both measurements and their
//! negative controls.
//!
//! **Wave AN** turned the `0x0FA2` reader into the typed view
//! [`gdraster::GdUnexplored`]: the 30-byte header (`u8, 4 x u32, u8, u16, u16, u32, u32`),
//! the five count-prefixed lists and the four 1024 × 1024 planes, with accessors named from
//! the engine's own read sites — `level` (the level grid), `grey` and `alpha` (the overlay
//! texel, written with the same byte by `0x8978BA`, hence equal on 594 / 683 rasters) and
//! `fourth` (provenance only: it receives the header's `u8@+0x18`). The header closes on
//! **683 / 683** containers; the body is exactly 4 MiB at a fixed **1024-byte pitch**. The
//! variable census therefore moves `0x0FA2` from `Unknown` to
//! [`variables::VariableSemantics::Unexplored`] — **interpreted at the container level**,
//! **not** at the pixel level — exactly **683** variables. What the planes' values *mean* for
//! the world is still not established (`evidence/wave-an-05-fog.md`).
//!
//! **Wave AO** closed the last big named-but-unparsed payload, the map's `0x1770`
//! **state-machine table**: [`gdstates::GdStateMachineTable`] reads `u32 count` and then every
//! entry (`u32 id`, three words, the machine, its states, their transitions, and the typed
//! conditions and actions) from the engine's own reader `0x8CFA10` and writer `0x8D1280`.
//! The names are the engine's: the state object prints `Begin State, Name: "%s", Transitions:
//! %i`, so `_NPC_0` is a machine and `_INIT` / `_IDLE` are states; each condition and action
//! class name is the golden image's RTTI (`FigureAlive`, `Talk`, `FigureSpawn`, …). The
//! layout closes **exactly** on **681 / 681** version-13 chunks of the wide population and the
//! typed view re-encodes byte-identically; the **two** chunk-version-7 containers are a
//! different reader path and are refused by version, so the census promotes **681** variables
//! and leaves those two `Unknown` (`evidence/wave-ao-05-states.md`).
//!
//! Wave W established the **semantics of one of those bits**: `Figure` (bit 4) is the cell a
//! figure stands on. The reading is measured against two references outside the lane — the
//! save's own `0x0010` unit-record stream (count: 683/683 lanes bounded, r 0.9957 against a
//! 0.054 null; cells: 14,978/14,978 `Figure` cells are unit-record cells on the 373 lanes
//! whose stream closes at 604 B/record) and the map's own `0x0C` placements (35.84 % exact
//! against a 0.09 % half-map null, 0.23 % under a 17 × 23 shift). [`gd::GdMainLane::figure_cells`]
//! is that *view*: it is not the
//! simulation's figure table, and `evidence/wave-w-11-gdstate.md` states the residual
//! (6.26 % of unit cells are not marked) and everything that is not proven. **Wave X** read two
//! words of the stream's records against references outside them: `+0` is the figure handle
//! (`1..=max_used`, unique) and `+40` is the figure's `UnitID`, the same word the map's
//! `0x0C +6` carries (5,860 / 6,072 exact, 1 / 72 under a `(17,23)` roll, 0 gap hits in the
//! shipped `Units` table over 15,390 values). [`gd::unit_record_handle`] and
//! [`gd::unit_record_unit_id`] are those reads; `evidence/wave-x-11-unitrec.md` has the
//! measurements, the decomposition of the residual and what is not proven.
//!
//! **Wave Y** established a second bit's semantics against the shipped `.map` the save
//! belongs to, not against the lane: `Blocked` (bit 2) is **the cell the map itself has
//! closed** — **99.946 %** of the 576,190 cells the map's own `0x2A` list names are `Blocked`
//! (per-lane minimum 99.298 %; **4.42 %** with the pair swapped; nulls 2.79 % random, 8.48 %
//! under a `(17,23)` roll), the documented resource-object band is **6,051 / 6,051 = 100 %**
//! and the tree band 76.0 %, and **126 of 100,849,881** height-0 (no-terrain) cells carry the
//! bit where an indifferent bit would set 2,643,466. The obvious reading is **refuted** by the
//! same measurement: `Blocked` is not a slope mask (a climb-2 cliff lifts the rate only
//! 1.25×). [`gd::GdMainLane::blocked_cells`] is that view; `P(Blocked | BuildingField) =
//! 53.93 %` stays unexplained and `Work` (bit 8) stays `unknown` — `evidence/wave-y-11-gdlanes.md`
//! lists every hypothesis it was tested against.
//!
//! **Wave AM** closed the `Figure` residual to a decomposition and to a *predictor*. The
//! **6.26 %** of unit records whose cell the lane does not mark is **three** populations:
//! **654** are of one of the **45** types no lane of the population ever marks, **367**
//! stand on a `BuildingField` cell, and **331** are neither (counted **lane-locally** —
//! which is what the crate can compute — the first group is **901** and the last **99**).
//! The obvious reading of the biggest group is **refuted** — those records are **not**
//! unplaced: **654 / 654** have an on-grid cell, none is at the origin and none shares a
//! cell with another record of its lane. The building group is not refused by the building
//! either (a record on a building cell carries the mark on **30.4 %** of the time) and the
//! mark is **not** moved to the building (**3 / 367**). What separates all three is **one
//! word of the record, at `+498`**: the records the lane leaves unmarked take five values
//! there and the records it marks take 24 others, and a rule over that word reproduces the
//! lane's `Figure` set on **15,978 / 15,980 = 99.987 %** of the measured records, held out
//! by lane. [`gd::unit_record_lane_marker`], [`gd::unit_record_lane_marks`] and
//! [`gd::GdMainLane::figure_residual`] are those reads; **the rule the simulation uses to
//! set `Figure` stays `unknown`** — `evidence/wave-am-05-figure.md` has the measurements,
//! the nulls and what is not proven.
//!
//! The `0x2F` save-info words used to be on that list. They are now decoded as the saving
//! figure's **sixteen equipment slot item ids** (`mapinfo` docs carry the evidence chain: the
//! writer/reader pair in the golden binary, the same 32 bytes in the save's own `0x0010`
//! unit-record stream, and the constant per-slot `ItemType2` across 67 map saves). The slot
//! *names* are still not attested, so none is invented.
//!
//! # The save contract after D21b and D21c
//!
//! `docs/DECISIONS.md` D21b accepts the three retail map saves that state `gdX = gdY = 0` and
//! store no display export, and D21c forbids refusing a save for being *wide*: every variable
//! is parsed, and an unknown one is labelled rather than dropped. Both are implemented here
//! and measured in `evidence/wave-ai-05-savecontract.md`:
//!
//! * [`MapInfo::parse`] accepts both grid encodings the corpus contains (`0×0` + no bytes and
//!   `128×128` + 49,152 bytes) and refuses every other declared size by name;
//!   [`MapInfo::parse_with`] still offers the pre-D21b [`GdFramePolicy::FrameRequired`], so the
//!   amendment is reversible. The empty encoding is what the golden writer emits from a zeroed
//!   capture descriptor, and the golden reader is size-generic (`X*Y*3`), so this is the
//!   retail path, not a tolerance.
//! * [`SaveFile::variables`] enumerates **every chunk occurrence** of the file and of every
//!   confirmed nested container ([`variables`]) — one row per variable, with its descriptor,
//!   its byte counts, and a `known`/`unknown` semantics label. That is the count D21c's
//!   sentence is measured by; it does not change the coverage map or the writer.
//!
//! One item-record lane is the exception, and it is the *only* one: lane 2 (record bytes
//! `4..6`) is an **item id**, measured over the retail corpus and corroborated by the
//! map-save DB container's `InventoryEquip` column — see
//! [`charsave::ITEM_ID_LANE`] and [`RawRecord::item_id`]. It is exposed as a *read-only
//! view*: the writer still copies every item record verbatim and the coverage map still
//! counts it `Unknown`, because this crate writes a field only when it can write the whole
//! field, and the rest of the record is open.
//!
//! The map-save player database ([`playerdb`]) carries the **same** item id in its
//! `InventoryEquip` record, and that field *is* written by
//! [`SaveFile::write_with_inventory_equip`] — the field is a whole `u16`, so writing it does
//! not require the rest of the record. The rest of that record stays a view and the `0x24`
//! payload stays opaque in the coverage map.
//!
//! # The round-trip contract, and what a check on it must prove
//!
//! [`SaveFile::reseal`] proves the writer copies an untouched file byte for byte.
//! [`SaveFile::write_with_hero`] proves the stronger thing: after one documented edit, the
//! **only** bytes that may differ are inside [`HeroPatch::touched`] (in the decoded payload)
//! and inside that one chunk's descriptor and re-compressed stored payload. The corpus test
//! asserts the file-level half — the header and every untouched chunk's stored bytes are
//! identical, and the byte runs before and after the edited chunk are identical — and it
//! carries a positive control that plants a corruption outside the edited span and shows the
//! check catching it.

pub mod census;
pub mod charsave;
pub mod commandstreams;
pub mod coverage;
pub mod display_export;
pub mod edits;
pub mod gd;
pub mod gdoffsets;
pub mod gdraster;
pub mod gdstates;
pub mod mapinfo;
pub mod playerdb;
pub mod save;
pub mod scriptvars;
pub mod variables;
pub mod wstr;

pub use charsave::{
    Hero, HeroPatch, ItemLaneStats, RawRecord, ABILITY_SLOT_COUNT, BASE_STATS_COUNT,
    BASE_STAT_NAMES, HERO_BLOCK_BYTES, ITEM_ID_LANE, ITEM_ID_OFFSET, ITEM_RECORD_BYTES, ITEM_WORDS,
};
pub use coverage::{CoverageRow, Span, SpanKind};
pub use display_export::{DisplayExport, DISPLAY_EXPORT_LANES};
pub use edits::{ChunkEdit, Dump, DumpEdit, DumpMemoGuard, SaveEdits, DUMP_NAME_BYTES};
pub use gd::{
    BlockedCells, CellAgreement, FigureAgreement, FigureCells, FigureResidual, GdMainLane,
    GdMainRecord, FIGURE_UNMARKED_LANE_MARKERS, GD_MAIN_RECORD_BYTES,
};
pub use gdoffsets::{GdOffsetsLane, GdOffsetsPair, GdOffsetsRecord};
pub use gdraster::{
    GdRaster, GdUnexplored, GdUnexploredHeader, GD_UNEXPLORED_BODY_BYTES, GD_UNEXPLORED_CHUNK_ID,
    GD_UNEXPLORED_PLANE_COUNT, GD_UNEXPLORED_PLANE_SIDE,
};
pub use gdstates::{
    GdAction, GdCondition, GdField, GdState, GdStateMachine, GdStateMachineEntry,
    GdStateMachineTable, GdTransition, GD_STATE_MACHINES_CHUNK_ID, GD_STATE_MACHINES_VERSION,
};
pub use mapinfo::{
    EquipmentEdit, GdFramePolicy, GdGrid, MapInfo, SaveName, EQUIPMENT_BLOCK_BYTES,
    EQUIPMENT_EMPTY, EQUIPMENT_SLOT_BYTES, EQUIPMENT_SLOT_COUNT, GD_GRID, GD_GRID_EMPTY,
    GD_STATE_BYTES,
};
pub use playerdb::{
    InventoryEquipEdit, InventoryRecord, PlayerDb, CHUNK_INVENTORY_EQUIP, CHUNK_PLAYER_MAIN,
    INVENTORY_RECORD_BYTES, INV_HEAD_MEASURED, INV_ONE_MEASURED, INV_TAIL_MEASURED,
};
pub use save::{GdMapView, NestedContainer, SaveChunk, SaveFile, SaveHeader, SaveKind, SaveNote};
pub use scriptvars::{ScriptVarKind, ScriptVarRow, ScriptVarTable};
pub use variables::{
    SaveDepth, SaveVariable, VariableCensus, VariableGroup, VariableGroupRole, VariableSemantics,
};

/// Parse a save image with the file name in the error chain, so a failure names its file
/// (`AGENTS.md`, rule "No panics on input": a reader never panics and never says nothing about where).
pub fn parse_named(bytes: &[u8], path: &std::path::Path) -> sf_core::error::R<SaveFile> {
    SaveFile::parse(bytes).map_err(|e| e.context(format!("in {}", path.display())))
}
