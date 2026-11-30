// SPDX-License-Identifier: GPL-3.0-or-later
//! The GD main lane (`0x1A` slot 0): one 5-byte record per map cell, and the `FlagBits`
//! word inside it.
//!
//! The lane lives in a map save's per-map GD container: outer chunk `0x{slot}0024` → a
//! nested ChunkFile → chunk `0x001A` slot `0`, version 6. Its decoded length is
//! `mapSize² × 5` (512² × 5 = 1,310,720 on the campaign maps, 256² × 5 = 327,680 and
//! 1024² × 5 = 5,242,880 on the two other map sizes measured). The 5-byte record is
//! `{u16 FlagBits, u16 Sector, u8 PathBits}` (`[RW]` J-04's writer/reader pair; re-measured
//! here — see `evidence/wave-v-11-raster.md` §5).
//!
//! # What is verified, and what is not
//!
//! **Verified (this crate's measurement + the golden binary's own accessors):**
//!
//! * The record is five bytes and the lane is a square grid — every decoded `0x1A` slot-0
//!   payload in the wave-V population closes as `side² × 5` with no remainder (683 streams;
//!   177 distinct).
//! * Bytes `0..2` are the `FlagBits` word and bytes `2..4` are the `Sector` word, in that
//!   order: bytes `0..2` take **211** distinct values over 45,613,056 cells while bytes
//!   `2..4` take **1,138** and reach 65,290, which is the signature of a flag word versus a
//!   run-local id. (Field *names* are `[RW]` J-04's; the order is what this census adds.)
//! * The six names in [`flag`] sit on the bits the engine's own `CGdWorld.GetFlag*`
//!   accessors read. The accessors are six eight-instruction bodies in `SpellForce.exe`,
//!   each a `shr ax, n` / `and ax, 1` on the word at `world + 0x1118A + (x + (y << 10)) × 6`:
//!
//!   | accessor | VA | shift | bit | mask |
//!   |---|---|---:|---:|---:|
//!   | `GetFlagBuildingField` | `0x00679080` | 1 | 1 | `0x0002` |
//!   | `GetFlagBlocked` | `0x00679020` | 2 | 2 | `0x0004` |
//!   | `GetFlagFigure` | `0x006790E0` | 4 | 4 | `0x0010` |
//!   | `GetFlagWater` | `0x00679170` | 6 | 6 | `0x0040` |
//!   | `GetFlagWork` | `0x006791A0` | — | 8 | `0x0100` |
//!   | `GetFlagShore` | `0x00679140` | 11 | 11 | `0x0800` |
//!
//!   `GetFlagWork` reads `byte[cell + 1] & 1`, which is bit 8 of the same little-endian
//!   word. The `y << 10` in every one of them is why [`GD_MAIN_ROW_STRIDE`] exists: the
//!   engine's in-memory world grid is 1024 columns wide whatever the map size, so the
//!   serialised lane and the mirror are the same per-cell array.
//!
//! **Not established:** the *meaning* of the flags beyond their names, and **eight bits the
//! corpus sets that no source in the tree names**. Over the same 45,613,056 cells bit 7
//! (`0x0080`) is set on 74.2%, bit 9 (`0x0200`) on 47.4%, bit 10 (`0x0400`) on 3.9%, and
//! bits 0, 3, 5, 12 and 13 on 0.007%..1.1% each. Bits 14 and 15 are never set. The rewrite
//! records bits 9 and 10 as unnamed; **bits 0, 3, 5, 7, 12 and 13 are also unnamed and are
//! also set**, which is a correction to that note and the reason this module names only six
//! constants and exports no `FlagBits` enumeration.
//!
//! Two relations the names predict do hold over the corpus and are asserted by the corpus
//! test with a negative control: `Water` and `Shore` are **mutually exclusive** (0 of
//! 760,635 water cells carry the shore bit), and a `Shore` cell has a water neighbour
//! **35×** more often than a cell chosen at random (71.5% against 2.0%). That corroborates
//! the orientation of those two bits; it does not name the other eight.
//!
//! # The `Figure` lane is the cell a figure stands on — measured, not assumed
//!
//! Wave W tested bit 4 against two references that are **outside** the lane
//! (`evidence/wave-w-11-gdstate.md`):
//!
//! * **The save's own unit-record stream.** Chunk `0x0010` of the same per-map container is
//!   the `SF_FigRecord` stream: `{u16 max_used, u32 count}` then `count` records. Over the
//!   **683** `0x1A/s0` lane occurrences in the 70 retail map saves, the number of cells with
//!   bit 4 set was **≤** that declared count on **683/683** lanes (Pearson **0.9957**; the
//!   same comparison against the *next* lane's count gives **0.054**).
//! * **The cells themselves.** On the **373** lanes whose `0x0010` stream closes at
//!   `6 + count × 604` bytes — the measured record size, `[reported]` wave T's
//!   `Eng_SaveUnitRecords_Load` — every one of the **14,978** `Figure` cells is a cell the
//!   unit records name (**14,978/14,978**), **115** lanes have the two cell sets *identical*,
//!   and a half-map roll of the record grid hits **0/14,978**.
//! * **The map's own placements.** 35.84 % of `Figure` cells are the exact cell of a
//!   `0x0C` placement the shipped `.map` file carries, against a half-map-roll null of
//!   0.09 % (0.23 % under a 17 × 23 shift, 0.09 % for a count-matched random draw) — a figure
//!   that has not moved since the map was authored.
//!
//! So [`GdMainLane::figure_cells`] is a **view**: "this lane marks this cell as the cell a
//! figure stands on". It is not the simulation's figure table — the save's `0x0010` stream is
//! that, and it stays `unknown` here beyond the count, the cell pair and the two words in the
//! next section. 6.26 % of the unit
//! cells in the clean population are *not* marked `Figure`; 583 of those 1,000 carry bit 9
//! alone and 367 carry a `BuildingField` combination, so the residue is a *state*
//! question (a figure inside a building, a figure the stream keeps but the lane does not
//! mark), not a bit-mapping question (`evidence/wave-w-11-gdstate.md` §5).
//!
//! # Two more words of the record, measured against references outside it
//!
//! Wave X read two further words of the same 604-byte record and tested each against an
//! artefact that is not the record (`evidence/wave-x-11-unitrec.md`):
//!
//! * **`+0` is the figure handle.** The engine's loader reads it first and indexes the figure
//!   table by it (`ReadU16(&ri)`; wave T's `Eng_SaveUnitRecords_Load`). On the 15,980 records
//!   of the clean streams every handle is `1..=max_used`, no stream repeats one, and
//!   `max(handle)` reaches `max_used` on **43** of 373 lanes; the same bound applied to the
//!   cell's `x` word fails on **4,513** records. [`unit_record_handle`].
//! * **`+40` is the figure's `UnitID`.** It equals the `UnitID` the map's own `0x0C +6`
//!   placement carries (chunk 2024, ledger `WP-Q-1`) on **5,860 / 6,072** records that still
//!   stand on an authored cell (96.51 %), falls to **1 / 72** under a `(17,23)`-cell roll, and
//!   every one of **15,390** non-zero values is a row of the shipped `Units` table with **0**
//!   in-range gap hits (the same words `+1` and `+7` land in gaps 978 and 1,401 times).
//!   [`unit_record_unit_id`].
//!
//! Neither read moves the coverage number: the `0x0010` payload stays opaque, and the other
//! 596 bytes of the record stay `unknown`. The 1,000 unmarked cells are now *decomposed*
//! rather than explained: **367** stand on a `BuildingField` cell, **654** are figures whose
//! `UnitID` is one of **45** types never marked on any lane, the union covers **669**, and
//! **331** are neither — a category and state split, not a single flag.
//!
//! # The residual: three populations, and one word that predicts them
//!
//! Wave AM worked the residual to the end (`evidence/wave-am-05-figure.md`). The **6.26 %**
//! (1,000 of the 15,980 records of the 373 clean lanes) is not one population, and the
//! obvious reading of the biggest group is **refuted**:
//!
//! * **The 654 are not unplaced records.** A record that occupies no cell would be
//!   off-grid, at the origin, or sharing a cell. **654 / 654** have an on-grid cell, **0**
//!   are at `(0,0)`, and **0** share a cell with another record of their lane. They are
//!   figures standing on real cells of a type the lane never marks on any lane — the 45
//!   types wave X named (towers the map must not place, `Unique…` boss and illusion
//!   variants, script summons).
//! * **The 367 on a `BuildingField` cell are not refused by the building.** A record that
//!   stands on a building cell carries the `Figure` mark on **160 / 527 = 30.4 %** of the
//!   time, against **14,820 / 15,453 = 95.9 %** off one. And the mark is **not** moved to
//!   the building: the building's own 4-connected component carries a `Figure` cell in
//!   **3 / 367** of the unmarked cases, against **160 / 160** of the marked ones.
//! * **The 331 are ordinary figures on ordinary ground** — none on a `BuildingField` cell,
//!   none `Blocked`, all with a non-zero `PathBits` — and the only thing they share is
//!   `+36 == 0`, which 6,337 *marked* records share as well.
//!
//! The two "named" groups are **population-wide** (the **45** types no lane of the
//! population ever marks). Counted **lane-locally** — which is what
//! [`GdMainLane::figure_residual`] can do — the first group is **901** instead of 654, all
//! of them on a `BuildingField` cell, and **99** records are in neither group instead of
//! 331. Both numbers are over the same 15,980 records.
//!
//! What does separate them is **one word of the record, at `+498`**. The records the lane
//! leaves unmarked take **five** values there (`41, 105, 124, 137, 142`); the records it
//! marks take **24** others. A rule over that one word reproduces the lane's `Figure` set
//! on **15,978 / 15,980 = 99.987 %** of the measured records — held out by lane, four folds
//! exact and the fifth wrong on two — and it is exact on **24 of the 25** maps. The two
//! exceptions are adjacent records of one type on one map, so the word is a *predictor*,
//! not the engine's rule: **the rule the simulation uses to set `Figure` stays `unknown`**.
//!
//! The word's **domain** is measured as well (`evidence/wave-an-05-fog.md` §4): **27**
//! distinct values over the 15,980 records — **22 marked-only**, **3 unmarked-only**
//! (`41`, `137`, `142`) and **2 mixed** (`105`, `124`, one marked record each). It is not a
//! type label: `42` alone spans **487** `UnitID`s, though 441 of 539 ids carry exactly one
//! value; and it is neither an owner id (the values recur across the three player names and
//! 59 files) nor a lane id (`42` is in 346 of 373 lanes). `+36 == 0` is necessary for an
//! unmarked record but 6,337 marked records have it too. No name is assigned.
//!
//! The crate therefore exposes the word ([`unit_record_lane_marker`], meaning `unknown`),
//! the measured value set ([`FIGURE_UNMARKED_LANE_MARKERS`]) and the decomposition
//! ([`GdMainLane::figure_residual`]) — and names no field for the word.
//!
//! # `Blocked` is the cell the map itself has closed — measured against the map
//!
//! Wave Y tested bit 2 against the shipped `.map` the save belongs to
//! (`evidence/wave-y-11-gdlanes.md`). Four legs, over the same 683 lane occurrences in 69
//! retail map saves (177 distinct payloads, 36 distinct maps, 186,908,672 cells):
//!
//! * **The map's own `0x2A` cell list.** Of the 576,190 cells that list names, **575,879
//!   (99.946 %)** are `Blocked` on the lane of every save of that map — per lane the rate
//!   never falls below **99.298 %** (482 lanes carry such a cell; on 410 of them *every* one
//!   is blocked), and the relation survives on the **557,953** of those cells that are
//!   neither water nor a two-unit-step cliff (**557,642 = 99.944 %**), so terrain is not the
//!   reason. Swapping the pair's two words gives **4.42 %**, and the nulls are **2.79 %**
//!   (the same number of random cells), **8.48 %** under a `(17,23)` roll and **5.63 %**
//!   under `(64,64)`.
//!   `0x2A`'s own meaning is `unknown`; what is measured is the containment.
//! * **The map's own objects (`0x1D`).** Object cells are `Blocked` on **1,295,256 /
//!   1,833,289 = 70.65 %**, against **5.69 %** of non-void cells over all — and per *type* the
//!   answer is all-or-nothing: **248** of the 583 types with ≥ 100 cells are blocked on
//!   **100 %** of their cells while **108** are blocked on **none**, which is the signature of
//!   per-type collision rather than of terrain. The documented resource band (`0x100..0x1FF`)
//!   is **6,051 / 6,051 = 100 %**; the tree band (`0x980..0xFFF`) is **76.0 %**.
//! * **No terrain, no bit.** 53.96 % of the cells have height byte `0` (outside the playable
//!   map). **126 of 100,849,881** of those are `Blocked` — **0.00012 %**, where an indifferent
//!   bit would give 2,643,466. No other named bit is set on one at all.
//! * **Water**, inside the lane: **2,295,393 / 2,669,980 = 85.97 %** of `Water` cells are
//!   `Blocked`, against the 5.69 % base rate.
//!
//! One reading is **refuted** by the same measurement, and it is the obvious one: `Blocked`
//! is *not* a slope mask. On the non-void cells a cliff (an orthogonal neighbour more than a
//! step away) raises the rate from **4.83 %** to **6.02 %** at a two-unit step and from
//! **4.73 %** to **6.92 %** at eight — a lift of **1.23×..1.47×**, not the order of magnitude a
//! passability-from-heights rule would give. So this crate does **not** derive the bit from the
//! heightmap, and does not offer [`BlockedCells`] as a stand-in for a passability grid.
//!
//! What the bit *causes* in the simulation is not measured; the reading is a view, not a
//! world. `P(Blocked | BuildingField) = 53.93 %` is **kept unexplained** (it is 9.47× the base
//! rate; 0 % of those cells are water, and neither cliffs (52.7 % vs 56.2 %) nor `0x2A`
//! (0.1 %) nor the map's objects (`0x1D` with `0x0B`, 1.4 %) account for it).
//!
//! # `Work` (bit 8) is a per-save state class, and nothing in the tree derives it
//!
//! Wave AE tested bit 8 against every reference the tree offers — over the same 683 lane
//! occurrences in 69 retail map saves — and **no artefact predicts it**. That is a measured
//! null, recorded so that a later rule has to beat it (`evidence/wave-ae-save.md`):
//!
//! * **State, not terrain, and not the map's own.** 15,948 cells over 255 lanes. The set varies
//!   by *player* on one map — `000_Greyfell.map` gives 6 cells in 32 `MicRaving` saves and 0 in
//!   three others, 13 and 15 in the two `horst` saves and 3 in one `udo` save — while one
//!   player's saves repeat it exactly. No reading of the shipped `.map` can produce that.
//! * **No authored cell is a `Work` cell: 0 of 15,948** on the map's `0x2A` blocked list, its
//!   `0x38` flagged list, its `0x3C` cell-state patch list (any value), a `0x23` portal, a
//!   `0x28` seed, a `0x0C` placement and a `0x0B` creo (`0x2A`, `0x0C` and `0x0B` are wave Y's
//!   legs; the other four are this measurement's). The nulls show the exclusion is not vacuous:
//!   a count-matched random draw lands on `0x3C` for **0.90 %** of cells, which is ≈144
//!   expected hits over 15,948, and a `(17,23)` roll lands on `0x38` for **3.06 %**. Wave Y's
//!   `0x3C` leg was read at the old un-prefixed stride and is superseded; this one uses the
//!   count-prefixed decode (`evidence/wave-ac-09-last.md`).
//! * **One sector per lane.** 231 of 255 lanes put every `Work` cell in a single `Sector` word,
//!   and across all 255 lanes the largest sector holds **0.978** of the `Work` cells against
//!   **0.529** for the lane's non-void cells. On this crate's own corpus the weakest of 6 lanes
//!   keeps **0.951** in one sector and a count-matched random draw reaches 0.9 on **0 of 6**
//!   lanes (`the_work_bit_is_one_sector_per_lane`). The `Sector` word is the strongest predictor
//!   the tree has, and it only *narrows* the set: one sector holds 54,811 cells while 235 of
//!   them are `Work`.
//! * **Patches, not points.** 77.85 % of `Work` cells have a `Work` 4-neighbour, and 4,342 of
//!   5,231 4-connected components fill at least 90 % of their bounding box (median 1.000) —
//!   but the largest components are branched ribbons, not rectangles.
//! * **Refuted: levelled ground.** 197 of 255 lanes hold an orthogonal `Work` pair at least two
//!   height units apart, so the set is not terrain the engine flattened.
//! * **Refuted: the apron of a `BuildingField`.** **0 of 15,948** `Work` cells are
//!   `BuildingField` cells, only 10.43 % touch one (a `(17,23)` roll gives 3.15 %), and
//!   **50.38 % are nine or more cells from the nearest** one (rolled 50.76 %).
//!
//! What the engine *does* with the bit is measured from its one engine caller: `GetFlagWork`
//! (`0x006791A0`, `mov al, byte [cell + 1]; and al, 1`) is called outside the script bindings
//! only at `0x006D1B2F`, inside a spiral search from a cell (`0x006D19E4`) that accepts a
//! candidate only when it is in bounds, has a non-zero `PathBits`, and is **not** `Work` — then
//! takes a `Figure` cell (after a further check) or an empty one. So the bit **excludes a cell
//! from being chosen as a place for something to stand**; it does not say what put it there.
//!
//! Because nothing derives it, this crate offers **no `Work` view**: a view would assert the
//! reading that this measurement refuses. Bit 8 keeps its Lua accessor's name and its meaning
//! stays `unknown`.

use sf_core::error::{Error, ErrorKind, R};

/// The chunk id of the GD main lane.
pub const GD_MAIN_CHUNK_ID: u16 = 0x001A;
/// The main lane's slot (`0x1A/s0`); slot 1 is the sector allocator.
pub const GD_MAIN_SLOT: u16 = 0;
/// One cell record: `{u16 FlagBits, u16 Sector, u8 PathBits}`.
pub const GD_MAIN_RECORD_BYTES: usize = 5;
/// The engine's in-memory row stride in cells (`y << 10` in every `GetFlag*` accessor).
pub const GD_MAIN_ROW_STRIDE: usize = 1024;
/// A sanity bound on the grid side; the largest map measured is 1024 cells wide.
pub const GD_MAIN_MAX_SIDE: usize = 4096;

/// The chunk id of the per-map unit-record stream: the `SF_FigRecord` records a save holds
/// (`0x0010`, all slots). Its *header* is `{u16 max_used, u32 count}`; of the record bodies
/// this crate reads the handle (`+0`), the cell pair (`+2`) and the `UnitID` (`+40`), and
/// nothing else.
pub const GD_UNIT_RECORD_CHUNK_ID: u16 = 0x0010;
/// The chunk id of the per-map **quest** chunk (`0x0013`).
///
/// Named by the parent knowledge base's map-save chunk list (`0x13 v1 quests`) and by the
/// rewrite's save-game playback note. The chunk's internals are not decoded here: the
/// chunk is read, carried and labelled, and its layout stays open.
pub const GD_QUEST_CHUNK_ID: u16 = 0x0013;
/// The unit-record stream's header: `u16 max_used` then `u32 count`.
pub const GD_UNIT_RECORD_HEADER_BYTES: usize = 6;
/// The serialised record size of the streams this crate measures a cell in (604 B).
///
/// Measured, not documented: **373** of the 683 lane occurrences in the wave-W population
/// close at exactly `header + count × 604`, and the other **310** carry a variable-length
/// record this crate does not decode (`evidence/wave-w-11-gdstate.md` §3).
pub const GD_UNIT_RECORD_BYTES: usize = 604;
/// The byte offset of the cell pair inside a 604-byte unit record: `u16 x`, `u16 y`.
pub const GD_UNIT_RECORD_CELL_AT: usize = 2;
/// The byte offset of the record's figure handle (`u16`) inside a 604-byte unit record.
///
/// The engine's loader reads this word before each record and uses it as the index into the
/// figure table (`ReadU16(&ri)` then `UnitFields(recBase + ri*0x2B3)`; wave T's
/// `Eng_SaveUnitRecords_Load`). Measured on the 15,980 records of the clean streams: every
/// value is `1..=max_used`, no stream repeats one, and `max(handle) == max_used` on 43 of the
/// 373 lanes (`evidence/wave-x-11-unitrec.md` §2).
pub const GD_UNIT_RECORD_HANDLE_AT: usize = 0;
/// The byte offset of the record's `UnitID` (`u16`) inside a 604-byte unit record.
///
/// The same id the map's `0x0C` placement carries at `+6` (a chunk-2024 `UnitID`, ledger
/// `WP-Q-1`). Measured: on the records that still stand on an authored placement, this word
/// equals the placement's `UnitID` on **5,860 / 6,072** (96.51 %) against 0 under a
/// `(17,23)`-cell roll; every non-zero value is a row of the shipped `Units` table
/// (`evidence/wave-x-11-unitrec.md` §3).
///
/// The golden binary's own loader corroborates the offset from a second, independent
/// direction: `Eng_SaveUnitRecords_Load` (`0x006B3600`) reads the record's fields in
/// order and stores the word at `+40` into `SF_FigRecord + 0x28` — the `unitId` the parent
/// knowledge base records (`evidence/wave-am-05-figure.md` §5).
pub const GD_UNIT_RECORD_UNIT_ID_AT: usize = 40;
/// The byte offset of the record's **lane marker word** (`u16` at `+498`) inside a 604-byte
/// unit record.
///
/// **The word is not named, and this crate does not name it.** It is the one word of the
/// record that partitions the measured population into the records the lane marks `Figure`
/// and the ones it does not: the records the lane leaves unmarked take exactly five values
/// there (`41, 105, 124, 137, 142`) and the records it marks take 24 others, and a rule
/// over that word alone reproduces the lane's `Figure` set on **15,978 / 15,980 = 99.987 %**
/// of the records of the 373 clean lanes, held out by lane (`evidence/wave-am-05-figure.md`
/// §4). The two exceptions are two adjacent records of one type on one map, so this is a
/// *predictor* and not the engine's rule — **the rule the simulation uses to set `Figure`
/// stays `unknown`**.
pub const GD_UNIT_RECORD_LANE_MARKER_AT: usize = 498;
/// The lane marker word values the measured population's lanes **never** mark `Figure` on.
///
/// **A measured set over one population, not an engine constant.** Over the 373 clean lanes
/// of the retail population (15,980 records), the word at
/// [`GD_UNIT_RECORD_LANE_MARKER_AT`] takes **27** distinct values in all. Unmarked records
/// take these five; marked records take 24 distinct values, of which **22 never occur on an
/// unmarked record**. The two shared values are **`105` and `124`**, each with exactly **one**
/// marked record — both on `P202_City_Of_Souls_2`, both the same `UnitID` — and those are the
/// predictor's only two errors (`evidence/wave-an-05-fog.md` §4).
pub const FIGURE_UNMARKED_LANE_MARKERS: [u16; 5] = [41, 105, 124, 137, 142];

/// The bits of the `FlagBits` word that an engine accessor names.
///
/// A name here is a *script-surface* name the golden image itself registers; it is not this
/// crate's guess. See the module docs for the accessor addresses and the bits they shift
/// out, and note that the corpus sets eight further bits that are **not** named here.
pub mod flag {
    /// `CGdWorld.GetFlagBuildingField` — bit 1.
    pub const BUILDING_FIELD: u16 = 0x0002;
    /// `CGdWorld.GetFlagBlocked` — bit 2.
    pub const BLOCKED: u16 = 0x0004;
    /// `CGdWorld.GetFlagFigure` — bit 4.
    pub const FIGURE: u16 = 0x0010;
    /// `CGdWorld.GetFlagWater` — bit 6.
    pub const WATER: u16 = 0x0040;
    /// `CGdWorld.GetFlagWork` — bit 8 (byte 1, bit 0 of the little-endian word).
    ///
    /// The name comes from the engine's script surface (`0x006791A0`, and the binding's own
    /// assert strings at `0x0068B06C` / `0x0068B0AC`); it is not a reading. The bit is a
    /// per-save, per-player state class that no authored artefact in the tree predicts
    /// (`evidence/wave-ae-save.md`), and the engine's one engine-side caller uses it to reject
    /// a cell as a place for something to stand. Meaning: `unknown`.
    pub const WORK: u16 = 0x0100;
    /// `CGdWorld.GetFlagShore` — bit 11.
    pub const SHORE: u16 = 0x0800;

    /// The union of the six named bits.
    pub const NAMED: u16 = BUILDING_FIELD | BLOCKED | FIGURE | WATER | WORK | SHORE;

    /// The two corpus-present bits the rewrite records as unnamed (`FUN_006C2B20` sets them
    /// from the neighbour terrain group). Named as constants so the exclusion above is
    /// checkable; they carry no meaning here.
    pub const UNNAMED_EDGE: u16 = 0x0200;
    /// The second corpus-present, unnamed terrain-group bit.
    pub const UNNAMED_RUN: u16 = 0x0400;

    /// Every constant above, for a "does this word use a bit nobody named" check.
    pub const RECORDED: u16 = NAMED | UNNAMED_EDGE | UNNAMED_RUN;
}

/// One 5-byte cell record of the GD main lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GdMainRecord {
    bytes: [u8; GD_MAIN_RECORD_BYTES],
}

impl GdMainRecord {
    /// Read a record from exactly five bytes, or `None` for any other length.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != GD_MAIN_RECORD_BYTES {
            return None;
        }
        let mut out = [0u8; GD_MAIN_RECORD_BYTES];
        out.copy_from_slice(bytes);
        Some(Self { bytes: out })
    }

    /// The record exactly as stored.
    pub fn bytes(&self) -> &[u8; GD_MAIN_RECORD_BYTES] {
        &self.bytes
    }

    /// `+0x00`: the `FlagBits` word.
    pub fn flag_bits(&self) -> u16 {
        u16::from_le_bytes([
            self.bytes.first().copied().unwrap_or_default(),
            self.bytes.get(1).copied().unwrap_or_default(),
        ])
    }

    /// `+0x02`: the tile's `Sector` id (the value the `0x1A/s1` allocator hands out).
    pub fn sector(&self) -> u16 {
        u16::from_le_bytes([
            self.bytes.get(2).copied().unwrap_or_default(),
            self.bytes.get(3).copied().unwrap_or_default(),
        ])
    }

    /// `+0x04`: `PathBits`.
    pub fn path_bits(&self) -> u8 {
        self.bytes.get(4).copied().unwrap_or_default()
    }

    /// Whether every bit in `mask` is set.
    pub fn has_flags(&self, mask: u16) -> bool {
        mask != 0 && self.flag_bits() & mask == mask
    }

    /// Whether any bit in `mask` is set.
    pub fn has_any_flag(&self, mask: u16) -> bool {
        self.flag_bits() & mask != 0
    }
}

/// A decoded GD main lane: a square grid of [`GdMainRecord`]s.
///
/// Owning rather than borrowing keeps [`crate::SaveFile::gd_main_lanes`] simple: a lane is
/// materialised only when a caller asks for the census, and the payload it came from is
/// already inflated by the container layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdMainLane {
    side: usize,
    bytes: Vec<u8>,
}

impl GdMainLane {
    /// Decode a lane whose side is known and whose length must be `side² × 5`.
    pub fn with_side(side: usize, bytes: Vec<u8>) -> R<Self> {
        if side > GD_MAIN_MAX_SIDE {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "GD main lane side {side} exceeds the {GD_MAIN_MAX_SIDE}-cell bound"
            )));
        }
        let expected = side
            .checked_mul(side)
            .and_then(|cells| cells.checked_mul(GD_MAIN_RECORD_BYTES));
        if expected != Some(bytes.len()) {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "GD main lane is {} bytes; a {side}×{side} grid of {GD_MAIN_RECORD_BYTES}-byte \
                 records is {}",
                bytes.len(),
                expected.map_or_else(|| "an overflow".to_string(), |n| n.to_string())
            )));
        }
        Ok(Self { side, bytes })
    }

    /// Decode a lane from its payload alone, deriving the side from its length.
    ///
    /// The side must be an exact square root: `512²×5` and `1024²×5` are accepted, a
    /// truncated or padded stream is refused with the length named.
    pub fn from_payload(bytes: Vec<u8>) -> R<Self> {
        if !bytes.len().is_multiple_of(GD_MAIN_RECORD_BYTES) {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "GD main lane is {} bytes, not a whole number of {GD_MAIN_RECORD_BYTES}-byte \
                 cell records",
                bytes.len()
            )));
        }
        let cells = bytes.len() / GD_MAIN_RECORD_BYTES;
        let side = cells.isqrt();
        if side.saturating_mul(side) != cells {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "GD main lane holds {cells} cell records, which is not a square grid"
            )));
        }
        Self::with_side(side, bytes)
    }

    /// The grid side in cells.
    pub fn side(&self) -> usize {
        self.side
    }

    /// How many cells the lane holds.
    pub fn cells(&self) -> usize {
        self.side.saturating_mul(self.side)
    }

    /// Whether the lane carries no cells.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The raw lane exactly as stored.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// One cell, or `None` outside the grid.
    pub fn record(&self, x: usize, y: usize) -> Option<GdMainRecord> {
        if x >= self.side || y >= self.side {
            return None;
        }
        let at = y
            .checked_mul(self.side)?
            .checked_add(x)?
            .checked_mul(GD_MAIN_RECORD_BYTES)?;
        let end = at.checked_add(GD_MAIN_RECORD_BYTES)?;
        GdMainRecord::from_bytes(self.bytes.get(at..end)?)
    }

    /// Every cell in row-major order: `side²` records, exactly as stored.
    pub fn records(&self) -> impl Iterator<Item = GdMainRecord> + '_ {
        // `with_side` proved the length is a whole number of records, so the remainder is
        // empty here; `as_chunks` is the borrow-checked way to say that without indexing.
        let (chunks, _remainder) = self.bytes.as_chunks::<GD_MAIN_RECORD_BYTES>();
        chunks.iter().map(|bytes| GdMainRecord { bytes: *bytes })
    }

    /// How many cells have **every** bit in `mask` set.
    pub fn cells_with_flags(&self, mask: u16) -> usize {
        self.count_cells(|record| record.has_flags(mask))
    }

    /// How many cells have **any** bit in `mask` set.
    pub fn cells_with_any_flag(&self, mask: u16) -> usize {
        self.count_cells(|record| record.has_any_flag(mask))
    }

    /// The union of every cell's `FlagBits` word: which bits this lane uses at all.
    pub fn bits_used(&self) -> u16 {
        self.records()
            .fold(0u16, |acc, record| acc | record.flag_bits())
    }

    /// The `Figure` lane: the cells this lane marks as the cell a figure stands on.
    ///
    /// This is a **view** over bit 4, whose reading is measured against the save's own unit
    /// records and the map's own placements (module docs, `evidence/wave-w-11-gdstate.md`).
    /// It is not the simulation's figure table: a figure table is the `0x0010` stream, and
    /// this crate reads only that stream's count and cell pair.
    pub fn figure_cells(&self) -> FigureCells<'_> {
        FigureCells { lane: self }
    }

    /// The `Blocked` lane: the cells the map itself has closed to a figure.
    ///
    /// This is a **view** over bit 2. The reading is measured against the shipped `.map` the
    /// save belongs to — its own `0x2A` cell list (99.946 % blocked, per-lane minimum
    /// 99.298 %), its `0x1D` objects (the resource band 100 %, the tree band 76 %, per type
    /// all-or-nothing) and the height-0 cells no named bit is set on — with four nulls and a
    /// refuted reading (`Blocked` is not a slope mask). Module docs and
    /// `evidence/wave-y-11-gdlanes.md` carry the numbers. It is **not** a passability grid for
    /// the simulation and does not say what the engine does with the bit.
    pub fn blocked_cells(&self) -> BlockedCells<'_> {
        BlockedCells { lane: self }
    }

    /// What the lane does with the cells of a `0x0010` unit-record stream, and the measured
    /// decomposition of the records it leaves unmarked.
    ///
    /// This is the **residual** of the `Figure` reading: the records whose cell the lane
    /// does not mark, split by the two things that separate them — the record's cell
    /// carries the lane's `BuildingField` bit, and the record's `UnitID` is one that no
    /// *marked* record of this lane carries.
    ///
    /// **`unit_id_never_marked` is lane-local.** It counts the records whose type this
    /// lane never marks; the wide population's population-wide figure (the **45** types no
    /// lane of the population ever marks) is smaller, and
    /// `evidence/wave-am-05-figure.md` §3 carries both numbers — **901** lane-local against
    /// **654** population-wide over the same 15,980 records.
    ///
    /// `None` when the stream does not close at the measured record size (604 B) — the same
    /// refusal [`unit_record_cells`] makes. `Some` with `records == 0` is an empty stream,
    /// which is a different thing.
    pub fn figure_residual(&self, unit_payload: &[u8]) -> Option<FigureResidual> {
        let cells = unit_record_cells(unit_payload)?;
        let mut out = FigureResidual {
            records: cells.len(),
            ..FigureResidual::default()
        };
        let mut marked_ids: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
        let mut unmarked: Vec<(bool, u16)> = Vec::new();
        for (index, (x, y)) in cells.iter().enumerate() {
            let record = self.record(*x, *y);
            let on_building_field =
                record.is_some_and(|record| record.has_flags(flag::BUILDING_FIELD));
            let is_marked = record.is_some_and(|record| record.has_flags(flag::FIGURE));
            let unit_id = unit_record_unit_id(unit_payload, index).unwrap_or_default();
            if is_marked {
                out.marked += 1;
                marked_ids.insert(unit_id);
            } else {
                out.unmarked += 1;
                unmarked.push((on_building_field, unit_id));
            }
        }
        for (on_building_field, unit_id) in unmarked {
            let never_marked = !marked_ids.contains(&unit_id);
            match (on_building_field, never_marked) {
                (true, true) => {
                    out.on_building_field += 1;
                    out.unit_id_never_marked += 1;
                    out.both += 1;
                }
                (true, false) => out.on_building_field += 1,
                (false, true) => out.unit_id_never_marked += 1,
                (false, false) => out.neither += 1,
            }
        }
        Some(out)
    }

    /// The largest `Sector` id in the lane, or `None` for an empty lane.
    pub fn max_sector(&self) -> Option<u16> {
        self.records().map(|record| record.sector()).max()
    }

    fn count_cells(&self, predicate: impl Fn(GdMainRecord) -> bool) -> usize {
        self.records().filter(|record| predicate(*record)).count()
    }
}

/// The figure count a `0x0010` unit-record stream declares, or `None` for a payload shorter
/// than its six-byte header.
///
/// The stream is `{u16 max_used, u32 count}` then `count` records (`[reported]` wave T: the
/// engine's `Eng_SaveUnitRecords_Load`). The count is returned **as declared** — it is a
/// diagnostic number that a comparison consumes, never an allocation size, so a corrupt
/// stream yields a number that fails a check instead of driving one.
pub fn unit_record_count(payload: &[u8]) -> Option<usize> {
    let header = payload.get(..GD_UNIT_RECORD_HEADER_BYTES)?;
    let count = u32::from_le_bytes([
        *header.get(2)?,
        *header.get(3)?,
        *header.get(4)?,
        *header.get(5)?,
    ]);
    usize::try_from(count).ok()
}

/// The cell one unit record declares, or `None` when the stream does not close at
/// `header + count × 604` bytes or the record index is past the count.
///
/// **This is the external reference, not a decoded unit record.** Only the cell pair the
/// measurement needed is read here (`u16 x`, `u16 y` at record `+2`); the handle and the
/// `UnitID` have their own accessors and no other byte of the record is read at all, and a
/// stream with a variable record size (310 of the 683 wave-W lane occurrences) is refused
/// rather than guessed at. The layout was located by scanning the cell pair against the
/// `Figure` lane and then confirmed by set containment — the evidence file states both
/// (`evidence/wave-w-11-gdstate.md` §3).
pub fn unit_record_cell(payload: &[u8], index: usize) -> Option<(usize, usize)> {
    let record = unit_record_bytes(payload, index)?;
    let x = record_word(record, GD_UNIT_RECORD_CELL_AT)?;
    let y = record_word(record, GD_UNIT_RECORD_CELL_AT.checked_add(2)?)?;
    Some((usize::from(x), usize::from(y)))
}

/// The figure handle one unit record declares (`u16` at record `+0`), or `None` when the
/// stream does not close at the measured record size or the index is past the count.
///
/// The handle is the record's own id in the save's figure table — the engine's loader reads
/// it and indexes by it (`[reported]` wave T's `Eng_SaveUnitRecords_Load`). Measured here:
/// on 15,980 records every handle is in `1..=max_used`, no stream repeats one, and
/// `max(handle)` reaches the header's `max_used` on 43 of 373 lanes
/// (`evidence/wave-x-11-unitrec.md` §2). It is a per-save handle, not a database row.
pub fn unit_record_handle(payload: &[u8], index: usize) -> Option<u16> {
    record_word(unit_record_bytes(payload, index)?, GD_UNIT_RECORD_HANDLE_AT)
}

/// The `UnitID` one unit record names (`u16` at record `+40`), or `None` when the stream does
/// not close at the measured record size or the index is past the count.
///
/// The id is read in the map's own vocabulary: `0x0C +6` is a chunk-2024 `UnitID`
/// (ledger `WP-Q-1`), and on the 6,072 records that still stand on an authored placement
/// this word equals that placement's `UnitID` on 5,860 (96.51 %), against 0 under a
/// `(17,23)` roll. A value of `0` occurs (182 of 15,980 records) and is **not** a `Units`
/// row: it is reported as stored, not silently mapped to "unknown"
/// (`evidence/wave-x-11-unitrec.md` §3).
pub fn unit_record_unit_id(payload: &[u8], index: usize) -> Option<u16> {
    record_word(
        unit_record_bytes(payload, index)?,
        GD_UNIT_RECORD_UNIT_ID_AT,
    )
}

/// The record's **lane marker word** (`u16` at `+498`), or `None` when the stream does not
/// close at the measured record size or the index is past the count.
///
/// **The word is not named.** It is the one word of the record that tells whether the lane
/// marks the record's cell `Figure`: the records the measured population's lanes leave
/// unmarked take exactly five values there and the records the lanes mark take 24 others
/// ([`FIGURE_UNMARKED_LANE_MARKERS`], [`GD_UNIT_RECORD_LANE_MARKER_AT`]). The value is
/// reported **as stored**, never mapped to a name this crate cannot attest
/// (`evidence/wave-am-05-figure.md` §4).
pub fn unit_record_lane_marker(payload: &[u8], index: usize) -> Option<u16> {
    record_word(
        unit_record_bytes(payload, index)?,
        GD_UNIT_RECORD_LANE_MARKER_AT,
    )
}

/// Whether the lane is predicted to mark this record's cell `Figure`, from the record alone.
///
/// **A prediction, not the engine's rule.** The engine's rule for setting `Figure` is not
/// observed; this predicts the lane's treatment from the record's lane marker word
/// ([`unit_record_lane_marker`]): a record whose word is one of
/// [`FIGURE_UNMARKED_LANE_MARKERS`] is predicted **not** to be marked and every other
/// record **to** be marked. Measured on the 373 clean lanes of the retail population
/// (15,980 records) that prediction is right on **15,978 / 15,980 = 99.987 %**, held out by
/// lane, and it is exact on **24 of the 25** maps; the two exceptions are two adjacent
/// records of one type on one map (`evidence/wave-am-05-figure.md` §4).
///
/// `None` when the stream does not close at the measured record size or the index is past
/// the count — the same refusal every other record read makes.
pub fn unit_record_lane_marks(payload: &[u8], index: usize) -> Option<bool> {
    let marker = unit_record_lane_marker(payload, index)?;
    Some(!FIGURE_UNMARKED_LANE_MARKERS.contains(&marker))
}

/// The 604 bytes of one record, or `None` when the stream does not close at the measured
/// record size or the index is past the declared count.
fn unit_record_bytes(payload: &[u8], index: usize) -> Option<&[u8]> {
    let count = unit_record_count(payload)?;
    if index >= count {
        return None;
    }
    let expected =
        GD_UNIT_RECORD_HEADER_BYTES.checked_add(count.checked_mul(GD_UNIT_RECORD_BYTES)?)?;
    if payload.len() != expected {
        return None;
    }
    let at = GD_UNIT_RECORD_HEADER_BYTES.checked_add(index.checked_mul(GD_UNIT_RECORD_BYTES)?)?;
    payload.get(at..at.checked_add(GD_UNIT_RECORD_BYTES)?)
}

/// One little-endian `u16` at `offset` inside a record, or `None` when the record is shorter.
fn record_word(record: &[u8], offset: usize) -> Option<u16> {
    let low = *record.get(offset)?;
    let high = *record.get(offset.checked_add(1)?)?;
    Some(u16::from_le_bytes([low, high]))
}

/// Every cell the `0x0010` stream's records declare, in record order, when the stream closes
/// at the measured record size.
///
/// `None` distinguishes "this stream has a record size this crate does not decode" from "a
/// stream with no records" (`Some(vec![])`), which is the difference a measurement needs.
pub fn unit_record_cells(payload: &[u8]) -> Option<Vec<(usize, usize)>> {
    let count = unit_record_count(payload)?;
    let expected =
        GD_UNIT_RECORD_HEADER_BYTES.checked_add(count.checked_mul(GD_UNIT_RECORD_BYTES)?)?;
    if payload.len() != expected {
        return None;
    }
    let mut cells = Vec::with_capacity(count.min(payload.len()));
    for index in 0..count {
        cells.push(unit_record_cell(payload, index)?);
    }
    Some(cells)
}

/// The `Figure` lane of a [`GdMainLane`]: one bit per cell, "a figure stands here".
///
/// The reading is measured, not assumed: the module docs have the references (the save's own
/// unit-record count and cells, the map's placements) and the residual. The view is
/// **not** the simulation's figure table and does not reconstruct one; it is the lane read
/// back so a caller can compare it with whatever it believes the world holds
/// ([`FigureCells::agree_with`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FigureCells<'a> {
    lane: &'a GdMainLane,
}

impl<'a> FigureCells<'a> {
    /// The grid side in cells.
    pub fn side(&self) -> usize {
        self.lane.side()
    }

    /// Whether the lane marks cell `(x, y)` as a figure's cell, or `None` outside the grid.
    ///
    /// `None` is not `false`: a cell that is not in the grid has no bit to report.
    pub fn at(&self, x: usize, y: usize) -> Option<bool> {
        flag_view_at(self.lane, flag::FIGURE, x, y)
    }

    /// How many cells the lane marks.
    pub fn count(&self) -> usize {
        flag_view_count(self.lane, flag::FIGURE)
    }

    /// Every marked cell, in row-major order.
    pub fn cells(&self) -> impl Iterator<Item = (usize, usize)> + 'a {
        flag_view_cells(self.lane, flag::FIGURE)
    }

    /// Compare the lane with a set of figure cells known from elsewhere.
    pub fn agree_with<I>(&self, known: I) -> FigureAgreement
    where
        I: IntoIterator<Item = (usize, usize)>,
    {
        flag_view_agreement(self.lane, flag::FIGURE, known)
    }
}

/// The `Blocked` lane of a [`GdMainLane`]: one bit per cell, "the map has closed this cell".
///
/// The reading is measured against the shipped `.map` the save belongs to, not against the
/// lane itself: module docs and `evidence/wave-y-11-gdlanes.md` carry the four legs (the map's
/// `0x2A` cell list, its `0x1D` objects, the height-0 cells, and the lane's own `Water`), the
/// nulls, and the one reading the measurement refutes (a slope mask — the lift is only
/// 1.23×..1.47×). The view is **not** a passability grid and says nothing about what the
/// simulation does with the bit; it is the lane read back so a caller can compare it with a
/// blocking model of its own ([`BlockedCells::agree_with`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockedCells<'a> {
    lane: &'a GdMainLane,
}

impl<'a> BlockedCells<'a> {
    /// The grid side in cells.
    pub fn side(&self) -> usize {
        self.lane.side()
    }

    /// Whether the lane marks cell `(x, y)` as blocked, or `None` outside the grid.
    ///
    /// `None` is not `false`: a cell that is not in the grid has no bit to report.
    pub fn at(&self, x: usize, y: usize) -> Option<bool> {
        flag_view_at(self.lane, flag::BLOCKED, x, y)
    }

    /// How many cells the lane marks.
    pub fn count(&self) -> usize {
        flag_view_count(self.lane, flag::BLOCKED)
    }

    /// Every marked cell, in row-major order.
    pub fn cells(&self) -> impl Iterator<Item = (usize, usize)> + 'a {
        flag_view_cells(self.lane, flag::BLOCKED)
    }

    /// Compare the lane with a set of blocked cells known from elsewhere.
    ///
    /// `known` may repeat a cell — two blockers in one cell are one cell here, because the lane
    /// has one bit per cell — and may name cells outside the grid, which are dropped rather
    /// than counted as a miss.
    pub fn agree_with<I>(&self, known: I) -> CellAgreement
    where
        I: IntoIterator<Item = (usize, usize)>,
    {
        flag_view_agreement(self.lane, flag::BLOCKED, known)
    }
}

/// Whether one cell carries every bit in `mask`, or `None` outside the grid.
fn flag_view_at(lane: &GdMainLane, mask: u16, x: usize, y: usize) -> Option<bool> {
    lane.record(x, y).map(|record| record.has_flags(mask))
}

/// How many cells carry every bit in `mask`.
fn flag_view_count(lane: &GdMainLane, mask: u16) -> usize {
    lane.cells_with_flags(mask)
}

/// Every cell that carries every bit in `mask`, in row-major order.
fn flag_view_cells<'a>(
    lane: &'a GdMainLane,
    mask: u16,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    let side = lane.side();
    lane.records()
        .enumerate()
        .filter(move |(_, record)| record.has_flags(mask))
        .filter_map(move |(index, _)| {
            let x = index.checked_rem(side)?;
            let y = index.checked_div(side)?;
            Some((x, y))
        })
}

/// Compare one bit of a lane with a set of cells known from elsewhere.
fn flag_view_agreement<I>(lane: &GdMainLane, mask: u16, known: I) -> CellAgreement
where
    I: IntoIterator<Item = (usize, usize)>,
{
    let side = lane.side();
    let mut known_cells: Vec<(usize, usize)> = known
        .into_iter()
        .filter(|(x, y)| *x < side && *y < side)
        .collect();
    known_cells.sort_unstable();
    known_cells.dedup();
    let shared = known_cells
        .iter()
        .filter(|(x, y)| flag_view_at(lane, mask, *x, *y) == Some(true))
        .count();
    CellAgreement {
        lane_cells: flag_view_count(lane, mask),
        known_cells: known_cells.len(),
        shared,
    }
}

/// How one lane bit and a set of cells known from elsewhere agreed: a measurement, not a
/// verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellAgreement {
    /// Cells the lane marks.
    pub lane_cells: usize,
    /// Distinct in-grid cells the caller named.
    pub known_cells: usize,
    /// Cells both agree on.
    pub shared: usize,
}

/// The agreement of a [`FigureCells`] view with known figure cells (the wave-W reading).
pub type FigureAgreement = CellAgreement;

/// What the lane does with the cells of a `0x0010` unit-record stream, and the measured
/// decomposition of the records it leaves unmarked.
///
/// The `Figure` bit marks the cell a figure stands on; **6.26 %** of the records of the
/// measured population stand on a cell the lane does not mark. That residual is not one
/// population. Over the 373 clean lanes of the retail population (15,980 records) it
/// splits into
///
/// | group | count | what it is |
/// |---|---:|---|
/// | the record's `UnitID` is one no lane of the population ever marks | **654** | the types the map never places — towers, `Unique…` boss and illusion variants, script summons |
/// | the record's cell carries the lane's `BuildingField` bit | **367** | a figure standing on a building's field |
/// | both | **352** | |
/// | **neither** | **331** | ordinary figures on ordinary ground |
///
/// (the union of the first two is **669**.) The obvious reading of the biggest group is
/// **refuted**: a record that occupies no cell would be off-grid, at the origin, or
/// sharing a cell, and **654 / 654** have an on-grid cell, **0** are at `(0,0)` and **0**
/// share a cell with another record of their lane. The building group is not refused by
/// the building either — a record on a building cell carries the mark on **160 / 527 =
/// 30.4 %** of the time — and the mark is not moved to the building, whose component
/// carries a `Figure` cell in only **3 / 367** of those cases.
///
/// **This struct is lane-local.** `unit_id_never_marked` counts the types *this lane*
/// never marks, which is a **wider** set than the population-wide one: over the same
/// 15,980 records the lane-local count is **901** (all of them on a `BuildingField` cell),
/// with **99** records in neither group, against the population-wide **654 / 367 / 331**.
/// The population-wide set is a property of the whole corpus and is carried in
/// `evidence/wave-am-05-figure.md`, not computed here.
///
/// This struct is the measurement, not a semantics: **the rule the simulation uses to set
/// `Figure` stays `unknown`** (`evidence/wave-am-05-figure.md`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FigureResidual {
    /// Unit records the stream declares.
    pub records: usize,
    /// Records whose cell the lane marks `Figure`.
    pub marked: usize,
    /// Records whose cell the lane does not mark.
    pub unmarked: usize,
    /// Of the unmarked: the record's cell carries the lane's `BuildingField` bit.
    pub on_building_field: usize,
    /// Of the unmarked: the record's `UnitID` is one that no *marked* record of **this
    /// lane** carries. **Lane-local** — see [`GdMainLane::figure_residual`].
    pub unit_id_never_marked: usize,
    /// Of the unmarked: both of the above.
    pub both: usize,
    /// Of the unmarked: neither of the above.
    pub neither: usize,
}

impl FigureResidual {
    /// The share of the records the lane does not mark, as a fraction of all records.
    ///
    /// `None` for an empty stream: there is no rate to state, and `0/0` must not read as a
    /// failure.
    pub fn unmarked_share(&self) -> Option<f64> {
        if self.records == 0 {
            return None;
        }
        Some(self.unmarked as f64 / self.records as f64)
    }

    /// The union of the two named groups — the records that are *either* on a building
    /// field *or* of a type the lane never marks.
    pub fn named_union(&self) -> usize {
        self.on_building_field + self.unit_id_never_marked - self.both
    }
}

impl CellAgreement {
    /// Cells the lane marks and the caller does not.
    pub fn lane_only(&self) -> usize {
        self.lane_cells.saturating_sub(self.shared)
    }

    /// Cells the caller names and the lane does not mark.
    pub fn known_only(&self) -> usize {
        self.known_cells.saturating_sub(self.shared)
    }

    /// `shared / lane_cells`, or `None` when the lane marks nothing — there is no precision
    /// to state for an empty set, and `0/0` must not read as a failure.
    pub fn lane_precision(&self) -> Option<f64> {
        if self.lane_cells == 0 {
            return None;
        }
        Some(self.shared as f64 / self.lane_cells as f64)
    }

    /// `shared / known_cells`, or `None` when the caller named no cell.
    pub fn known_recall(&self) -> Option<f64> {
        if self.known_cells == 0 {
            return None;
        }
        Some(self.shared as f64 / self.known_cells as f64)
    }

    /// Whether the two sets are the same set (two empty sets are identical, so a caller that
    /// needs a non-vacuous identity must also require a non-zero count).
    pub fn is_identity(&self) -> bool {
        self.lane_cells == self.known_cells && self.shared == self.known_cells
    }
}
