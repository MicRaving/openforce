// SPDX-License-Identifier: GPL-3.0-or-later
//! The map save's save-info chunk `0x2F` and the GD state block (`docs/FORMATS.md` §5.2).
//!
//! `0x2F` payload layout (`reported` in FF §4.5, re-measured here; field meanings corrected by
//! docs/spec/SAVE-01.md (SAVE-01-04): the writer 0x005BA720 stores the avatar's level first, and the
//! four T-001 saves read 1 before and 2 after the hero's level-up):
//!
//! ```text
//! +0x00  u8     the saving avatar's level (figure record byte 25; 0 with no avatar)
//! +0x01  wstr   map path, "map\" and ".map" stripped ("Campaign3\P209_Kathai")
//! ??     wstr   the save's label     ("AUTOSAVE", "QUICKSAVE" or the typed name)
//! ??     u32    timestamp            (Unix seconds)
//! ??     u8     bit 0x800 of a figure word (see below)
//! ??     u8     0xFF, or byte +0x14E of a table row (see below)
//! ??     u16    the figure record's word at +0xB6 (reads 1 in every sample)
//! ??     16 × u16 the current player figure's equipment item ids, slot 0..15
//! ??     u32 gdX, u32 gdY        (128,128 with a frame; 0,0 with no frame)
//! ??     gdX*gdY*3 bytes          (49,152 B, absent when gdX = gdY = 0)
//! ```
//!
//! # The 16 words are the figure's equipment slots — `verified`
//!
//! This crate carried these words as "map metadata, positions documented, meaning not" until
//! Wave T. They are **item ids of the saving player's figure record**: the engine's
//! `SF_FigRecord` keeps a sixteen-word item-slot array at record offset `+0x96`, and the
//! save-info writer copies it into `0x2F` verbatim. Three independent readings agree:
//!
//! 1. **The writer and the reader, in the golden binary.** `CAppSession`'s save-info writer at
//!    VA `0x005BA720` writes `0x6B2850(figure, id)` (the `u16` at `figure + id*0x2B3 + 0xB6`)
//!    and then sixteen `0x6B26A0(figure, id, slot)` words; that getter is
//!    `mov ax, [figure + id*0x2B3 + slot*2 + 0x96]`. The reader at `0x005802B0` reads exactly
//!    sixteen `u16` back into the same struct. The two agree on the field order, and the
//!    payload's length closes exactly (`prefix + 49_152`, measured on every sample).
//! 2. **The save's own unit-record stream.** The 32 bytes appear inside chunk `0x0010` (the
//!    `SF_FigRecord` stream) of the current map's nested container: exactly once in 66 of 67
//!    map saves and twice in one, never absent (`evidence/wave-t-11-gd.md` §2). Two different
//!    writers in two different chunks emit the same equipment block.
//! 3. **The shipped item table.** Over 67 map saves, every non-zero word is a chunk-2003
//!    `ItemID`, and the row's `ItemType2` is **constant per slot**: slot 0 is class `1` on
//!    all 65 values, slot 1 is `7`/`8` on all 67, slot 2 is `2`/`10` on all 67, slot 3 is
//!    `9` on 59 of 60 (one `7`), slot 4 `6`, slot 5 `3`, slot 6 `6`, and slots 7..15 are
//!    empty. A constant per-slot item class is what an equipment array is; it is not what a
//!    run-local handle or a per-map counter looks like. (`evidence/wave-t-11-gd.md` §3.)
//!
//! What is **not** proven, and therefore not named: the *meaning* of each slot index (no
//! source in the tree names slot `0` "head" or slot `1` "weapon"), the `ItemType2` vocabulary,
//! and whether the retail game re-reads this copy on load. The slot words are typed as item
//! ids and nothing more; [`EquipmentEdit`] is the only write this module offers.
//!
//! # The GD state block is a display export — a picture, not state
//!
//! `docs/FORMATS.md` §5.2 recorded a live disagreement: the `sfreslo` rewrite's wave K
//! (`[RW]`) calls the block a 128 × 128 downsampled **display export**, while its later
//! `WP-P27-9` measures the same block and leaves its *semantics* `UNKNOWN`. Wave V tested it
//! (`evidence/wave-v-11-raster.md`): the producer reading survives and the "state view"
//! reading does not.
//!
//! * **Not a map state view.** Over 70 retail map saves, two saves of the **same map** differ
//!   by as much as two saves of **different** maps (mean |per-byte difference| 51.0 for the
//!   same player on the same map, 72.6 for a different player on the same map, 51.8 across
//!   different maps), and no lane of the block correlates with that map's own heightmap above
//!   the wrong-map baseline (mean |r| 0.259 against 0.242). A terrain, fog or figure grid
//!   would make same-map pairs far closer; this does the opposite.
//! * **Is a frame.** All **67** blocks were rendered and reviewed in one contact sheet: every
//!   one is a coherent 3-D scene — terrain, buildings, figures, trees, snow, lava, water, night
//!   palettes — and the Campaign3 autosave carries the save dialog (two buttons) drawn over
//!   the scene, a screen element rather than a world one. Lag-1 spatial correlation is
//!   0.87 / 0.91 / 0.91 for the three lanes and ≈ 0 after a shuffle; the values span the full
//!   0..255 range. Three further saves store `gdX = gdY = 0` and no block at all — a save that
//!   captured no frame ([`GdGrid::Empty`] below).
//! * **What "semantics UNKNOWN" means now.** The producer claim and the `WP-P27-9` claim are
//!   not alternatives: the bytes are colour components of a rendered frame, and they carry no
//!   simulation meaning to decode. What stayed `UNKNOWN` is only which camera and UI state
//!   produced the frame, and that is not something a save can answer.
//!
//! So this module keeps the 49,152 bytes verbatim and exposes them as a [`DisplayExport`] —
//! it does not reinterpret them, the writer copies them unchanged, and nothing in this crate
//! reconstructs world state from them.
//!
//! # The block is optional, and `gdX = gdY = 0` says so — `verified`, D21b
//!
//! Three of the 70 retail map saves in the wide population state `gdX = gdY = 0` and store
//! **no block**: `CAMPAIGN3\Test~AUTOSAVE.sav` (a 129-byte `0x2F`), `MicRaving~AUTOSAVE.sav`
//! at the `SAVE` root (125 bytes) and `Fallen Hero~.sav` (57 bytes). All three were **written
//! by the retail game** (they are saves it produced), so the encoding is valid, and the field
//! is a *written* empty region rather than a size the loader computes:
//!
//! 1. **The writer writes the caller's descriptor.** The save-info writer at VA `0x005BA720`
//!    takes `{u32 gdX, u32 gdY, void *state}` and emits `gdX`, `gdY`, then exactly
//!    `gdX*gdY*3` bytes (`evidence/wave-t-11-gd.md` §2). A zeroed descriptor is therefore
//!    written as two zero words and no bytes — the writer has no 128 anywhere in it.
//! 2. **The reader is size-generic.** `Eng_SaveGame_ReadGdState` (`0x005928D0`) is handed the
//!    same `{X, Y, X*Y*3}` shape and reads `X*Y*3` bytes; on `0×0` it reads nothing and the
//!    stream continues at the chunk end (`knowledge\CURRENT\10_FILE_FORMATS.md` §4.5). If the
//!    size were derived at load, the two words would be redundant with the payload length.
//! 3. **Nothing else in the file is missing.** `MicRaving~AUTOSAVE.sav` (1,127,226 bytes)
//!    carries a complete 512×512 `0x1A/s0` lane and a 166-record `0x0010` stream; its `0x2F`
//!    payload closes exactly at the two grid words (`125 = prefix + 8 + 0`). The save is not
//!    truncated — the *frame* is absent while the state is whole. A tile-time hypothesis
//!    ("autosaves have no frame") is **refuted** by the same population: the Campaign3
//!    `P209_Kathai` autosave carries a 128×128 frame with the save dialog in it.
//!
//! What the three saves have in common is *not* established (two name `AUTOSAVE` and one has
//! no campaign path at all); that the writer emitted an empty capture descriptor is.
//!
//! **The adjusted path (D21b).** [`MapInfo::parse`] accepts both encodings the corpus contains
//! — `0×0` with no bytes ([`GdGrid::Empty`]) and `128×128` with 49,152 bytes
//! ([`GdGrid::Square128`]) — and refuses every other declared size, naming it. Nothing is
//! synthesised: an empty export is [`DisplayExport::empty`] and [`MapInfo::gd_state`] is
//! `None`, so a caller can never mistake "no frame" for "a black frame". A save-info writer
//! that has no captured frame emits `GdGrid::Empty::words()` (`(0, 0)`) followed by
//! `GdGrid::Empty::byte_len()` (0) bytes — exactly what the golden writer does with a zeroed
//! descriptor — instead of inventing a block. The pre-D21b strict behaviour is kept as
//! [`GdFramePolicy::FrameRequired`], so the amendment is reversible and still has a test:
//! under it the three files fail by name again.

use sf_core::error::{Error, ErrorKind, R};
use sf_io::bytes::Cursor;

use crate::display_export::DisplayExport;
use crate::wstr::WStr;

/// The display export is square, and the size is fixed by the `gdX`/`gdY` words.
pub const GD_GRID: usize = 128;
/// `128 × 128 × 3` bytes: one Blue, one Green and one Red byte per pixel.
pub const GD_STATE_BYTES: usize = GD_GRID * GD_GRID * 3;
/// The empty display export: `gdX = gdY = 0` and no bytes. A save that captured no frame.
pub const GD_GRID_EMPTY: usize = 0;
/// How many equipment slots a figure record carries (`SF_FigRecord + 0x96`, 16 × `u16`).
pub const EQUIPMENT_SLOT_COUNT: usize = 16;
/// The byte width of the whole equipment array: `16 × u16`.
pub const EQUIPMENT_BLOCK_BYTES: usize = EQUIPMENT_SLOT_COUNT * 2;
/// The slot word's stride in the save-info payload.
pub const EQUIPMENT_SLOT_BYTES: usize = 2;
/// The empty-slot marker: a slot word of `0` carries no item.
pub const EQUIPMENT_EMPTY: u16 = 0;

/// The two display-export sizes a retail save-info payload declares, and the byte extent each
/// one implies. `gdX = gdY = 0` with no block is the retail encoding of "no frame was
/// captured" (see the module docs and `evidence/wave-ai-05-savecontract.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GdGrid {
    /// `gdX = gdY = 0`, zero bytes: the field the writer emitted from a zeroed descriptor.
    Empty,
    /// `gdX = gdY = 128`, 49,152 bytes: a downsampled frame of the screen.
    Square128,
}

impl GdGrid {
    /// Classify the two grid words, or `None` for a size the corpus does not contain.
    ///
    /// Only the two measured encodings are returned; a `64×64` (or any other) declaration is
    /// not scaled, not guessed at and not read as a different size.
    pub fn of(x: u32, y: u32) -> Option<Self> {
        match (usize::try_from(x).ok()?, usize::try_from(y).ok()?) {
            (GD_GRID_EMPTY, GD_GRID_EMPTY) => Some(Self::Empty),
            (GD_GRID, GD_GRID) => Some(Self::Square128),
            _ => None,
        }
    }

    /// The two words a writer emits for this encoding.
    pub fn words(self) -> (u32, u32) {
        match self {
            Self::Empty => (GD_GRID_EMPTY as u32, GD_GRID_EMPTY as u32),
            Self::Square128 => (GD_GRID as u32, GD_GRID as u32),
        }
    }

    /// The block length the words imply: `gdX × gdY × 3`.
    pub fn byte_len(self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Square128 => GD_STATE_BYTES,
        }
    }

    /// The grid side in cells, or `None` for the empty export (which has no side).
    pub fn side(self) -> Option<usize> {
        match self {
            Self::Empty => None,
            Self::Square128 => Some(GD_GRID),
        }
    }

    /// Whether the save stored no frame at all.
    pub fn is_empty(self) -> bool {
        self == Self::Empty
    }

    /// The label the census and the report use.
    pub fn label(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Square128 => "128x128",
        }
    }
}

/// Which grid encodings a save-info payload may declare.
///
/// [`GdFramePolicy::Retail`] is the contract `docs/DECISIONS.md` D21b sets: both encodings the
/// retail corpus contains are accepted. [`GdFramePolicy::FrameRequired`] is the pre-D21b
/// strict contract, kept so the amendment is reversible and testable — under it a
/// `gdX = gdY = 0` save is refused by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GdFramePolicy {
    /// Accept `0×0` + no bytes and `128×128` + 49,152 bytes (the D21b contract).
    Retail,
    /// Accept only `128×128` + 49,152 bytes (the contract before D21b).
    FrameRequired,
}

/// A `wstr` attribute of a save: the campaign path and the level name of a map save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveName {
    /// The chunk this came from.
    pub chunk_id: u32,
    /// The decoded text (unpaired surrogates become U+FFFD; `had_unpaired` says so).
    pub text: String,
    /// The raw units, so a width-preserving write is possible.
    pub units: Vec<u16>,
    /// Whether decoding the units met an unpaired surrogate.
    pub had_unpaired: bool,
}

impl SaveName {
    fn from_wstr(chunk_id: u32, value: &WStr) -> Self {
        Self {
            chunk_id,
            text: value.text(),
            units: value.units.clone(),
            had_unpaired: value.had_unpaired,
        }
    }
}

/// The decoded view of a map save's `0x2F` chunk.
///
/// `gd_state` is the closed display export, held verbatim; it is `None` when the save stored
/// no frame (`gdX = gdY = 0`), which is not the same answer as a block of zeros.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapInfo {
    /// The chunk id this view came from (`0x2F`).
    pub chunk_id: u32,
    /// `+0x00` the saving avatar's level (figure record byte 25); 0 for a save with no avatar.
    /// Formerly read as a "save-format version"; SAVE-01-04 settles it.
    pub avatar_level: u8,
    /// `+0x01` the map path, `map\` and `.map` stripped (e.g. `Campaign\000_Greyfell`).
    pub map_path: SaveName,
    /// `+0x01 + wstr` the save's label: `AUTOSAVE`, `QUICKSAVE` or the name the player typed.
    pub label: SaveName,
    /// Timestamp, Unix seconds.
    pub timestamp: u32,
    /// The `u8` that reads 0 in every sample measured. `reported` (disassembly of the writer
    /// at VA `0x005BA720`): it is bit `0x800` of a dword at a figure record's `+0x16`,
    /// written as `([word] >> 11) & 1`. The meaning of the flag is unknown.
    pub byte_after_timestamp: u8,
    /// The `u8` that reads 0 in every sample measured. `reported` (same writer): it is
    /// `0xFF`, or byte `+0x14E` of a table row selected by an accessor this crate has not
    /// decoded. Carried as measured, not interpreted.
    pub byte_after_that: u8,
    /// The `u16` that reads 1 in every sample measured: the saving figure's `+0xB6` word,
    /// written by `0x6B2850`. Its meaning is **unknown**; it is carried as measured.
    pub word_one: u16,
    /// The saving player figure's sixteen equipment slot words, `SF_FigRecord + 0x96`,
    /// each an item id (`GameData.cff` chunk 2003) or [`EQUIPMENT_EMPTY`].
    pub equipment: [u16; EQUIPMENT_SLOT_COUNT],
    /// Where the equipment array starts inside the decoded payload.
    pub equipment_at: usize,
    /// `gdX`, which the GD-reader contract fixes at 128 (`0` = no frame was captured).
    pub gd_x: u32,
    /// `gdY`, likewise.
    pub gd_y: u32,
    /// Which of the two legal encodings the two words declare.
    pub gd_grid: GdGrid,
    /// `gdX × gdY × 3` bytes of display export, verbatim — `None` when the save stored no
    /// frame, never a zero-filled block standing in for one.
    pub gd_state: Option<Box<[u8; GD_STATE_BYTES]>>,
    /// Where the GD state block starts inside the decoded payload.
    pub gd_state_at: usize,
    /// The decoded payload length this view was parsed from.
    pub payload_len: usize,
}

impl MapInfo {
    /// Parse the decoded payload of a `0x2F` chunk under the D21b contract
    /// ([`GdFramePolicy::Retail`]).
    pub fn parse(chunk_id: u32, payload: &[u8]) -> R<Self> {
        Self::parse_with(chunk_id, payload, GdFramePolicy::Retail)
    }

    /// Parse the decoded payload of a `0x2F` chunk under an explicit grid policy.
    ///
    /// [`GdFramePolicy::FrameRequired`] is the pre-D21b contract and exists so the amendment
    /// is reversible (and so its refusal keeps a test); the save path uses
    /// [`GdFramePolicy::Retail`] and therefore loads the three `gdX = gdY = 0` retail saves.
    pub fn parse_with(chunk_id: u32, payload: &[u8], policy: GdFramePolicy) -> R<Self> {
        let payload_len = payload.len();
        let mut cursor = Cursor::new(payload);
        let avatar_level = cursor.u8()?;
        let campaign = WStr::read(&mut cursor)?;
        let level = WStr::read(&mut cursor)?;
        let timestamp = cursor.u32()?;
        let byte_after_timestamp = cursor.u8()?;
        let byte_after_that = cursor.u8()?;
        let word_one = cursor.u16()?;
        let equipment_at = cursor.position();
        let mut equipment = [EQUIPMENT_EMPTY; EQUIPMENT_SLOT_COUNT];
        for slot in equipment.iter_mut() {
            *slot = cursor.u16()?;
        }
        let gd_x = cursor.u32()?;
        let gd_y = cursor.u32()?;
        let gd_state_at = cursor.position();
        let grid = match GdGrid::of(gd_x, gd_y) {
            Some(GdGrid::Empty) if policy == GdFramePolicy::FrameRequired => {
                return Err(Error::new(ErrorKind::Schema).context(format!(
                    "chunk 0x{chunk_id:08x} declares an empty GD grid (0×0) with no block; the \
                     FrameRequired policy refuses it (the contract before D21b), and the retail \
                     contract is {GD_GRID}×{GD_GRID} or 0×0"
                )));
            }
            Some(grid) => grid,
            None => {
                return Err(Error::new(ErrorKind::Schema).context(format!(
                    "chunk 0x{chunk_id:08x} declares a GD grid of {gd_x}×{gd_y}; the reader \
                     contract is {GD_GRID}×{GD_GRID} (a frame) or 0×0 (no frame), and this crate \
                     does not guess another size"
                )));
            }
        };
        let tail = payload_len.saturating_sub(gd_state_at);
        let expected = grid.byte_len();
        if tail != expected {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "chunk 0x{chunk_id:08x} has {tail} bytes after the grid words; the contract for \
                 gdX*gdY*3 is exactly {expected} (gdX = {gd_x}, gdY = {gd_y})"
            )));
        }
        let gd_state = if expected == 0 {
            None
        } else {
            let mut state = Box::new([0u8; GD_STATE_BYTES]);
            let bytes = payload
                .get(gd_state_at..gd_state_at.saturating_add(expected))
                .ok_or_else(|| {
                    Error::new(ErrorKind::Parse).context(format!(
                        "chunk 0x{chunk_id:08x}: the {expected}-byte display export is outside \
                         the {payload_len}-byte payload"
                    ))
                })?;
            state.copy_from_slice(bytes);
            Some(state)
        };
        Ok(Self {
            chunk_id,
            avatar_level,
            map_path: SaveName::from_wstr(chunk_id, &campaign),
            label: SaveName::from_wstr(chunk_id, &level),
            timestamp,
            byte_after_timestamp,
            byte_after_that,
            word_one,
            equipment,
            equipment_at,
            gd_x,
            gd_y,
            gd_grid: grid,
            gd_state,
            gd_state_at,
            payload_len,
        })
    }

    /// One equipment slot's raw word (`0` = empty), or `None` for a slot index outside
    /// `0..16`.
    ///
    /// The slot **order** is the figure record's own (`+0x96 + slot*2`), not a re-ordering
    /// this crate chose. What each slot index *means* is not attested, so no slot is named.
    pub fn equipment_slot(&self, slot: usize) -> Option<u16> {
        if slot >= EQUIPMENT_SLOT_COUNT {
            return None;
        }
        self.equipment.get(slot).copied()
    }

    /// One equipment slot's item id, or `None` for an out-of-range slot **or** an empty
    /// slot (`0`).
    pub fn equipment_item(&self, slot: usize) -> Option<u16> {
        match self.equipment_slot(slot)? {
            EQUIPMENT_EMPTY => None,
            id => Some(id),
        }
    }

    /// How many of the sixteen slots carry an item id (6 on the golden save, at most 7 across
    /// the corpus; slots 7..15 are empty in every sample measured).
    pub fn equipment_used(&self) -> usize {
        self.equipment
            .iter()
            .filter(|word| **word != EQUIPMENT_EMPTY)
            .count()
    }

    /// The Blue lane (`[rw]` wave K's first lane) of one GD cell, or `None` out of range.
    pub fn lane_blue(&self, x: usize, y: usize) -> Option<u8> {
        self.display_export().blue(x, y)
    }

    /// The Green lane of one GD cell, or `None` out of range.
    pub fn lane_green(&self, x: usize, y: usize) -> Option<u8> {
        self.display_export().green(x, y)
    }

    /// The Red lane of one GD cell, or `None` out of range.
    pub fn lane_red(&self, x: usize, y: usize) -> Option<u8> {
        self.display_export().red(x, y)
    }

    /// The 49,152-byte block as a **display export**: a 128 × 128 downsampled frame of the
    /// scene, lanes Blue/Green/Red, not a state grid.
    ///
    /// For a save that stored no frame this is [`DisplayExport::empty`] (`0 × 0`, no bytes) —
    /// not a black frame and not an error.
    ///
    /// See [`crate::display_export`] for what the measurement establishes and what the
    /// block is *not*.
    pub fn display_export(&self) -> DisplayExport<'_> {
        // The size is fixed by `MapInfo::parse` (0 × 0 or 128 × 128 × 3, checked), so the
        // branch that would be `None` cannot be reached from a parsed `MapInfo`; the view is
        // empty rather than guessed if it ever is.
        self.gd_state
            .as_deref()
            .map(|bytes| bytes.as_slice())
            .and_then(|bytes| DisplayExport::new(GD_GRID, GD_GRID, bytes))
            .unwrap_or_else(DisplayExport::empty)
    }

    /// The display-export bytes exactly as stored: 49,152 bytes, or an empty slice when the
    /// save stored no frame (`gdX = gdY = 0`).
    pub fn gd_state_bytes(&self) -> &[u8] {
        self.gd_state
            .as_deref()
            .map(|bytes| bytes.as_slice())
            .unwrap_or(&[])
    }

    /// Whether the save stored a frame at all.
    pub fn has_display_export(&self) -> bool {
        self.gd_grid == GdGrid::Square128
    }

    /// The decoded payload length this view consumes, for the coverage map.
    pub fn covered_len(&self) -> usize {
        self.gd_state_at.saturating_add(self.gd_grid.byte_len())
    }

    /// The payload length this view was parsed from (as recorded at parse time).
    pub fn payload_len(&self) -> usize {
        self.payload_len
    }
}

/// A typed edit to one of the save-info equipment slots.
///
/// The field is a `u16`, so this is a length-preserving write: the `0x2F` payload keeps its
/// length, the chunk keeps its descriptor arithmetic, and the file keeps its length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EquipmentEdit {
    /// The equipment slot, `0..16`.
    pub slot: usize,
    /// The new item id (a `GameData.cff` chunk-2003 `ItemID`), or [`EQUIPMENT_EMPTY`].
    pub item_id: u16,
}

impl EquipmentEdit {
    /// The span inside the **decoded `0x2F` payload** this edit writes, as `(offset, length)`.
    ///
    /// `(map_info.equipment_at + slot × 2, 2)`. The offset is payload-relative because the
    /// equipment array lives in the save-info chunk itself, not in a nested container
    /// (contrast [`crate::InventoryEquipEdit`], whose span is relative to the inner
    /// `InventoryEquip` payload).
    pub fn touched(&self, equipment_at: usize) -> (usize, usize) {
        (
            equipment_at.saturating_add(self.slot.saturating_mul(EQUIPMENT_SLOT_BYTES)),
            EQUIPMENT_SLOT_BYTES,
        )
    }

    /// Whether an offset inside the decoded `0x2F` payload is one this edit writes.
    pub fn touches(&self, equipment_at: usize, offset: usize) -> bool {
        let (at, len) = self.touched(equipment_at);
        offset >= at && offset < at.saturating_add(len)
    }
}
