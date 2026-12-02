// SPDX-License-Identifier: GPL-3.0-or-later
//! The save file: container, class, typed views, coverage and the two writers
//! (`docs/FORMATS.md` §5).
//!
//! Every `.sav` is a ChunkFile **v3** with 16-byte descriptors (§5). Two classes exist in
//! the retail corpus and this reader decides between them on the **chunk inventory**, never
//! on the header's `fileType` word at `+0x0C`:
//!
//! * **char save** — a chunk `0x1B59` (v8 carries the hero block; some also carry `0x1B5A`
//!   v1: `u32 n` + `n` 72-byte records, `n = 0` in every retail file; SAVE-01). The header
//!   word is `0xA1` in most samples but `0x9A` in 7 of the 19 measured retail char saves, so
//!   it is a correlate and not a classifier (see [`SaveFile::classify`], which records the
//!   word as a note instead).
//! * **map save** — chunks `0x1C` (the file name of the current map's platform dump, e.g.
//!   `000_Greyfell.sav`, which load opens from the save folder's `temp`; SAVE-01), `0x2F`
//!   (save-info + optional display export) and `0x24`/`0x{slot}0024` (nested DB/GD
//!   containers). The slot number is **not** a role:
//!   [`SaveFile::player_db`] finds the player DB by the `0x07D7 InventoryEquip` chunk it holds.
//! * **`Unknown`** — neither inventory. The reader says so and preserves the bytes; it
//!   never guesses a class from a header word.
//!
//! # The three writers
//!
//! * [`SaveFile::reseal`] re-emits the container byte for byte from the source's stored
//!   payloads, original zlib streams included. This is the writer rule's *proof*: nothing
//!   was rewritten on the way through.
//! * [`SaveFile::write_with_hero`] re-computes exactly one chunk (`0x1B59`) from a typed
//!   [`HeroPatch`] and copies every other stored payload verbatim. The diff between a
//!   written file and its source therefore falls inside [`HeroPatch::touched`] plus the
//!   re-encoded descriptor and zlib stream of that one chunk.
//! * [`SaveFile::write_with_inventory_equip`] edits one `u16` item id two container levels
//!   down, and [`SaveFile::write_with_equipment_item`] edits one `u16` equipment slot in the
//!   `0x2F` save-info chunk — both length-preserving, both copying every other chunk by
//!   content.

use sf_core::error::{Error, ErrorKind, R};
use sf_io::chunkfile::ChunkFile;

use crate::charsave::{CharSave, HERO_BLOCK_BYTES};
use crate::coverage::{CoverageBuilder, Span};
use crate::display_export::DisplayExport;
use crate::gd::GdMainLane;
use crate::mapinfo::{
    EquipmentEdit, MapInfo, EQUIPMENT_BLOCK_BYTES, EQUIPMENT_SLOT_COUNT, GD_STATE_BYTES,
};
use crate::playerdb::{InventoryEquipEdit, PlayerDb, INVENTORY_RECORD_BYTES, INV_ITEM_ID_OFFSET};
use crate::wstr::WStr;

/// The chunk id of a char save's hero payload.
pub const CHUNK_CHAR_HERO: u32 = 0x0000_1B59;
/// The optional char-save chunk that follows the hero payload.
pub const CHUNK_CHAR_EXTRA: u32 = 0x0000_1B5A;
/// A map save's save-name chunk.
pub const CHUNK_MAP_NAME: u32 = 0x0000_001C;
/// A map save's save-info chunk.
pub const CHUNK_MAP_INFO: u32 = 0x0000_002F;
/// A map save's nested container chunks: slot 0 is the player DB, slots 1.. are per-map GD.
pub const CHUNK_MAP_NESTED: u16 = 0x0024;
/// The per-map container's own name chunk: a `wstr` map path (`0x1C`, the same id as the
/// outer save-name chunk, in the nested container rather than the file).
pub const CHUNK_MAP_PATH: u16 = 0x001C;

/// The container version every save uses.
pub const SAVE_CONTAINER_VERSION: u32 = 3;

/// The 20-byte file header, stored verbatim and never interpreted beyond the version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveHeader {
    pub magic: u32,
    pub version: u32,
    /// Informational (`docs/FORMATS.md` §3.1, E-1 is open).
    pub x: u32,
    /// `fileType` / saveVer as stored. **Not** the class discriminator — see
    /// [`SaveFile::classify`].
    pub y: u32,
    pub pad: u32,
}

/// Whether a chunk whose typed view fails to decode is an error or a recorded note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Strictness {
    /// A chunk the original loader could not read is an error naming that chunk.
    Strict,
    /// Keep the payload, record the reason, let the file load and re-seal.
    Preserve,
}

/// The class of a save, decided on the chunk inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveKind {
    /// A char save: chunk `0x1B59` present.
    Char,
    /// A map save: `0x2F` or a `0x{slot}0024` nested container present.
    Map,
    /// Neither inventory. The bytes are preserved and the reason is recorded.
    Unknown,
}

impl SaveKind {
    /// The label used in the census and the report.
    pub fn label(self) -> &'static str {
        match self {
            SaveKind::Char => "char",
            SaveKind::Map => "map",
            SaveKind::Unknown => "unknown",
        }
    }
}

/// One chunk of a save: its descriptor plus its **decoded** payload.
///
/// The stored (on-disk) bytes are not duplicated here — [`SaveFile::stored_payload`]
/// recovers them from [`SaveFile::raw`] with the descriptor's offset, so a parsed save
/// costs one copy of the file plus one copy of the decoded payloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveChunk {
    /// The full v3 id word: low half the chunk id, high half the slot.
    pub id: u32,
    /// High half of `id`.
    pub slot: u16,
    /// Low half of `id`.
    pub base_id: u16,
    /// Chunk flags; bit 0 means the payload is zlib.
    pub flags: u16,
    /// Stored payload length.
    pub data_size: u32,
    /// Chunk format version.
    pub version: u16,
    /// Inflated length for a flagged chunk; 0 otherwise.
    pub decompressed_size: u32,
    /// Offset of the payload in the source file. Set by the parser.
    pub payload_offset: usize,
    /// The decoded payload (inflated when the chunk is flagged).
    pub payload: Vec<u8>,
}

/// A note the reader attaches to a file: what it did not decode and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveNote {
    /// The chunk the note is about, or `None` for the container as a whole.
    pub chunk_id: Option<u32>,
    pub note: String,
}

/// A nested ChunkFile found inside a `0x24`-family payload, confirmed by parsing it.
///
/// The nested container's own chunks are **not** decoded here: the save-GD census is
/// 99.92% opaque (`docs/FORMATS.md` §5.2) and the rewrite defers world playback. What is
/// recorded is the structural fact — where the container starts, its header words and how
/// many chunks it holds — which is enough for the writer and for a future deep read.
/// [`SaveFile::variables`] enumerates every one of those chunks, with the four this crate
/// interprets named and the rest labelled `unknown` (`crate::variables`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NestedContainer {
    /// The outer chunk the nested container was found in.
    pub outer_chunk_id: u32,
    /// Offset of the nested container's first byte inside the outer payload.
    pub at: usize,
    /// The nested container's header words.
    pub version: u32,
    pub x: u32,
    pub y: u32,
    /// How many chunks the nested container holds.
    pub chunks: usize,
}

/// A per-map GD container of a map save: the map it names, the `0x1A` slot-0 lane it holds,
/// and the unit-record stream that bounds and locates the lane's `Figure` cells.
///
/// The container is the `0x24` family's per-map slot (`0x{slot}0024`); its payload starts with
/// a name and then a nested ChunkFile (`docs/FORMATS.md` §5). Nothing here is decoded beyond
/// the four chunks named: `0x1C` (the map path, read as a `wstr`), `0x1A/s0` (the lane), and
/// `0x0010` (the unit-record count and, when the record size is the measured 604 bytes, the
/// cells). Everything else in the container stays opaque and stays in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdMapView {
    /// The outer chunk's full v3 id (`0x{slot}0024`).
    pub chunk_id: u32,
    /// High half of `chunk_id`: which per-map slot this container sits in.
    pub slot: u16,
    /// The nested `0x1C` text, when it decodes (a map path such as
    /// `map\\Campaign3\\P209_Kathai.map`). Its *meaning* is the container's own label; this
    /// crate does not require it to resolve to a file.
    pub map_path: Option<String>,
    /// The `0x1A` slot-0 lane, when its length closes as `side² × 5`.
    pub lane: Option<GdMainLane>,
    /// The count the `0x0010` unit-record stream declares, when its header decodes.
    pub unit_records: Option<usize>,
    /// The cells those unit records declare, when the stream closes at the measured record
    /// size; `None` means "a record size this crate does not decode", not "no figures".
    pub unit_record_cells: Option<Vec<(usize, usize)>>,
}

/// A parsed save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveFile {
    /// The class, decided on the chunk inventory.
    pub kind: SaveKind,
    /// The 20-byte header, verbatim.
    pub header: SaveHeader,
    /// The chunks in file order, with decoded payloads.
    pub chunks: Vec<SaveChunk>,
    /// The char-save view, when this is a char save with a decodable `0x1B59` payload.
    pub char: Option<CharSave>,
    /// The map save's `0x2F` view, when present and decodable.
    pub map_info: Option<MapInfo>,
    /// The map save's `0x1C` name, when present.
    pub map_name: Option<crate::mapinfo::SaveName>,
    /// The nested containers found in the `0x24` family.
    pub nested: Vec<NestedContainer>,
    /// What the reader decoded and what it preserved, per chunk.
    pub coverage: Vec<Span>,
    /// Notes: undecoded chunks, header-word observations, tolerance decisions.
    pub notes: Vec<SaveNote>,
    /// The original file bytes. The writers copy stored payloads from here.
    pub raw: Vec<u8>,
    /// The platform dumps decoded more than once while a [`SaveFile::memo_dumps`] guard lives.
    pub(crate) memo: crate::edits::DumpMemo,
}

/// Decode a `wstr` payload to text, or `None` when it is not one.
///
/// Used for the per-map `0x1C` name, which is a saved string in the container rather than a
/// typed field of this crate's contract: a name that does not decode leaves the view's field
/// `None` and costs nothing else.
fn wstr_text(payload: &[u8]) -> Option<String> {
    WStr::read(&mut sf_io::bytes::Cursor::new(payload))
        .ok()
        .map(|value| value.text())
}

impl SaveFile {
    /// Parse a save image.
    ///
    /// Errors name the byte that failed: a bad magic or an unsupported container version
    /// is refused up front, a chunk that declares zlib and does not inflate to its
    /// `decompressedSize` is a named failure, and a corrupt hero or save-info payload is
    /// a `Parse` error with the chunk id. Nothing is clamped and nothing panics.
    ///
    /// **Strict on purpose:** a chunk this reader cannot decode is an error, not a load
    /// with the failure hidden in a note. The opt-in tolerant path is
    /// [`SaveFile::parse_preserving`], and a caller that wants it has to name it.
    pub fn parse(bytes: &[u8]) -> R<Self> {
        let mut save = Self::open(bytes)?;
        save.project(Strictness::Strict)?;
        Ok(save)
    }

    /// Parse a save image **preservingly**: the container walk is strict (a bad magic, a
    /// bad version and a stream that does not inflate are still errors), but a chunk whose
    /// *typed view* fails to decode is recorded in [`SaveFile::notes`] with the reason,
    /// its payload is kept verbatim, and the file still loads and still re-seals
    /// byte-identically.
    ///
    /// This is the deliberate, caller-named tolerance: it exists so tooling can inspect a
    /// broken save without losing a byte. It is never what [`SaveFile::parse`] does, so a
    /// malformed hero or save-info payload can never be silently swallowed on the main
    /// path.
    pub fn parse_preserving(bytes: &[u8]) -> R<Self> {
        let mut save = Self::open(bytes)?;
        save.project(Strictness::Preserve)?;
        Ok(save)
    }

    /// Read a save from disk, with the path in the error chain. Strict, like `parse`.
    pub fn load(path: &std::path::Path) -> R<Self> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        crate::parse_named(&bytes, path)
    }

    /// The shared half of both parses: the container walk. It has no tolerant half — a bad
    /// magic, an unsupported version and a stream that does not inflate are errors on both
    /// paths. The only difference between `parse` and `parse_preserving` is what
    /// [`SaveFile::project`] does with a chunk whose typed view fails, and that difference
    /// is one `if` in `project`, not a second copy of the container walk.
    fn open(bytes: &[u8]) -> R<Self> {
        let container = ChunkFile::parse(bytes)?;
        let h = container.header();
        let header = SaveHeader {
            magic: h.magic,
            version: h.version,
            x: h.x,
            y: h.y,
            pad: h.pad,
        };
        if header.version != SAVE_CONTAINER_VERSION {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "container version {} is not {SAVE_CONTAINER_VERSION}: every save uses the \
                 v3 container, and this reader does not re-interpret another layout",
                header.version
            )));
        }
        let mut chunks = Vec::with_capacity(container.chunks().len());
        for descriptor in container.chunks() {
            let payload = container.payload(descriptor, bytes).map_err(|e| {
                e.context(format!(
                    "chunk 0x{:08x} (version {}) payload",
                    descriptor.id, descriptor.version
                ))
            })?;
            chunks.push(SaveChunk {
                id: descriptor.id,
                slot: descriptor.slot(),
                base_id: descriptor.base_id(),
                flags: descriptor.flags,
                data_size: descriptor.data_size,
                version: descriptor.version,
                decompressed_size: descriptor.decompressed_size,
                payload_offset: descriptor.payload_offset(),
                payload,
            });
        }

        let mut notes = Vec::new();
        let kind = Self::classify(&header, &chunks, &mut notes);
        Ok(Self {
            kind,
            header,
            chunks,
            char: None,
            map_info: None,
            map_name: None,
            nested: Vec::new(),
            coverage: Vec::new(),
            notes,
            raw: bytes.to_vec(),
            memo: Default::default(),
        })
    }

    /// The class, decided on the chunk inventory. The header word is recorded as a note.
    fn classify(header: &SaveHeader, chunks: &[SaveChunk], notes: &mut Vec<SaveNote>) -> SaveKind {
        let has_hero = chunks.iter().any(|c| c.base_id == 0x1B59 && c.slot == 0);
        if has_hero {
            // Measured over the retail char saves in %SPELLFORCE_INSTALL%\save\CHAR: the
            // header word is 0xA1 in 12 of 19 files and 0x9A in 7. Classifying on it would
            // misclassify a third of the corpus, so the inventory decides and the word is
            // only reported.
            let word = header.y;
            if word != 0xA1 {
                notes.push(SaveNote {
                    chunk_id: None,
                    note: format!(
                        "header fileType is 0x{word:02X}, not 0xA1; the class is decided by \
                         the 0x1B59 chunk, not by this word"
                    ),
                });
            }
            return SaveKind::Char;
        }
        let has_map = chunks.iter().any(|c| {
            c.base_id == CHUNK_MAP_INFO as u16 || (c.base_id == CHUNK_MAP_NESTED && c.slot == 0)
        });
        if has_map {
            return SaveKind::Map;
        }
        notes.push(SaveNote {
            chunk_id: None,
            note: format!(
                "class Unknown: no 0x1B59 chunk and no 0x2F/0x24 chunk (header fileType \
                 0x{:02X}, {} chunks); the bytes are preserved and nothing was guessed",
                header.y,
                chunks.len()
            ),
        });
        SaveKind::Unknown
    }

    /// Project the chunks into the typed views and build the coverage map.
    ///
    /// `strict` decides what a chunk whose typed view fails to decode means. `Strict`
    /// returns the error with the chunk id attached — the main path never swallows one.
    /// `Preserve` records it in `notes`, keeps the payload verbatim and carries on, which
    /// is the opt-in path a tool uses to inspect a save it cannot fully read.
    fn project(&mut self, strict: Strictness) -> R<()> {
        let mut coverage: Vec<Span> = Vec::new();
        for (index, chunk) in self.chunks.iter().enumerate() {
            let id = chunk.id;
            let len = chunk.payload.len();
            match chunk.base_id {
                0x1B59 => match CharSave::parse(index, id, chunk.version, &chunk.payload) {
                    Ok(cs) => {
                        coverage.extend(cs.coverage.iter().copied());
                        self.char = Some(cs);
                    }
                    Err(e) => {
                        if strict == Strictness::Strict {
                            return Err(e.context(format!(
                                "chunk 0x{id:08x} (version {}) hero payload",
                                chunk.version
                            )));
                        }
                        self.notes.push(SaveNote {
                            chunk_id: Some(id),
                            note: format!("hero payload not decoded: {e}"),
                        });
                        let mut b = CoverageBuilder::new();
                        let _ = b.unknown(id, 0, len, "hero_payload_not_decoded", len);
                        coverage.extend(b.seal(id, len));
                        continue;
                    }
                },
                0x2F => match MapInfo::parse(id, &chunk.payload) {
                    Ok(info) => {
                        SaveFile::coverage_for_mapinfo(&mut self.notes, &mut coverage, &info, len);
                        self.map_info = Some(info);
                    }
                    Err(e) => {
                        if strict == Strictness::Strict {
                            return Err(e.context(format!(
                                "chunk 0x{id:08x} (version {}) save-info payload",
                                chunk.version
                            )));
                        }
                        self.notes.push(SaveNote {
                            chunk_id: Some(id),
                            note: format!("save-info payload not decoded: {e}"),
                        });
                        let mut b = CoverageBuilder::new();
                        let _ = b.unknown(id, 0, len, "save_info_not_decoded", len);
                        coverage.extend(b.seal(id, len));
                        continue;
                    }
                },
                0x1C => match WStr::read(&mut sf_io::bytes::Cursor::new(&chunk.payload)) {
                    Ok(name) => {
                        let encoded = name.encoded_len();
                        let mut b = CoverageBuilder::new();
                        let _ = b.typed(id, 0, encoded.min(len), "save_name", len);
                        if encoded > len {
                            let _ = b.unknown(id, len, len, "short_save_name", len);
                        } else {
                            let _ = b.unknown(id, encoded, len, "save_name_padding", len);
                        }
                        coverage.extend(b.seal(id, len));
                        self.map_name = Some(crate::mapinfo::SaveName {
                            chunk_id: id,
                            text: name.text(),
                            units: name.units,
                            had_unpaired: name.had_unpaired,
                        });
                    }
                    Err(e) => {
                        if strict == Strictness::Strict {
                            return Err(e.context(format!(
                                "chunk 0x{id:08x} (version {}) save-name payload",
                                chunk.version
                            )));
                        }
                        self.notes.push(SaveNote {
                            chunk_id: Some(id),
                            note: format!("save-name payload not decoded: {e}"),
                        });
                        let mut b = CoverageBuilder::new();
                        let _ = b.unknown(id, 0, len, "save_name_not_decoded", len);
                        coverage.extend(b.seal(id, len));
                    }
                },
                0x24 => {
                    // A nested container: confirm the candidate by round-trip parsing it,
                    // then record the structure and leave the payload opaque.
                    let found =
                        sf_io::chunkfile::nested_container_offset(&chunk.payload).and_then(|at| {
                            let inner = chunk.payload.get(at..)?;
                            let container = ChunkFile::parse(inner).ok()?;
                            Some(NestedContainer {
                                outer_chunk_id: id,
                                at,
                                version: container.header().version,
                                x: container.header().x,
                                y: container.header().y,
                                chunks: container.len(),
                            })
                        });
                    match found {
                        Some(n) => self.nested.push(n),
                        None => self.notes.push(SaveNote {
                            chunk_id: Some(id),
                            note: "no nested ChunkFile confirmed inside the payload".to_string(),
                        }),
                    }
                    let mut b = CoverageBuilder::new();
                    let _ = b.unknown(id, 0, len, "nested_db_gd_container_opaque", len);
                    coverage.extend(b.seal(id, len));
                }
                _ => {
                    let mut b = CoverageBuilder::new();
                    let label: &'static str = match chunk.base_id {
                        0x1B5A => "char_extra_chunk_0x1B5A_opaque",
                        _ => "chunk_preserved_opaque",
                    };
                    let _ = b.unknown(id, 0, len, label, len);
                    coverage.extend(b.seal(id, len));
                    self.notes.push(SaveNote {
                        chunk_id: Some(id),
                        note: format!(
                            "chunk 0x{id:08x} (version {}) is preserved verbatim; this crate \
                             decodes no layout for it",
                            chunk.version
                        ),
                    });
                }
            }
        }
        coverage.sort_by_key(|s| (s.chunk_id, s.start));
        self.coverage = coverage;
        Ok(())
    }

    /// The `0x2F` coverage map: every documented prefix word `Typed`, the GD state block
    /// `Unknown` (closed as a structure, not decoded) and anything left over as `Unknown`.
    fn coverage_for_mapinfo(
        notes: &mut Vec<SaveNote>,
        coverage: &mut Vec<Span>,
        info: &MapInfo,
        len: usize,
    ) {
        let id = info.chunk_id;
        let mut b = CoverageBuilder::new();
        let mut at = 0usize;
        let _ = b.typed(id, at, at.saturating_add(1), "saveinfo.avatar_level", len);
        at = at.saturating_add(1);
        let campaign_bytes = 4usize
            .saturating_add(info.map_path.units.len().saturating_mul(2))
            .min(len.saturating_sub(at));
        let _ = b.typed(
            id,
            at,
            at.saturating_add(campaign_bytes),
            "saveinfo.map_path",
            len,
        );
        at = at.saturating_add(campaign_bytes);
        let level_bytes = 4usize
            .saturating_add(info.label.units.len().saturating_mul(2))
            .min(len.saturating_sub(at));
        let _ = b.typed(
            id,
            at,
            at.saturating_add(level_bytes),
            "saveinfo.label",
            len,
        );
        at = at.saturating_add(level_bytes);
        let _ = b.typed(id, at, at.saturating_add(4), "saveinfo.timestamp", len);
        at = at.saturating_add(4);
        let _ = b.typed(id, at, at.saturating_add(1), "saveinfo.byte_0", len);
        at = at.saturating_add(1);
        let _ = b.typed(id, at, at.saturating_add(1), "saveinfo.byte_1", len);
        at = at.saturating_add(1);
        let _ = b.typed(id, at, at.saturating_add(2), "saveinfo.word_1", len);
        at = at.saturating_add(2);
        let meta_len = EQUIPMENT_BLOCK_BYTES;
        let _ = b.typed(
            id,
            at,
            at.saturating_add(meta_len),
            "saveinfo.equipment_item_ids",
            len,
        );
        at = at.saturating_add(meta_len);
        let _ = b.typed(id, at, at.saturating_add(4), "saveinfo.gd_x", len);
        at = at.saturating_add(4);
        let _ = b.typed(id, at, at.saturating_add(4), "saveinfo.gd_y", len);
        at = at.saturating_add(4);
        if at != info.gd_state_at {
            notes.push(SaveNote {
                chunk_id: Some(id),
                note: format!(
                    "save-info prefix is {} bytes by the documented field order but the \
                     reader consumed {}; the difference is preserved as unknown",
                    at, info.gd_state_at
                ),
            });
        }
        let _ = b.unknown(
            id,
            info.gd_state_at,
            info.gd_state_at.saturating_add(info.gd_grid.byte_len()),
            "gd_state_128x128x3_display_export",
            len,
        );
        coverage.extend(b.seal(id, len));
    }

    /// The char-save view, when this is a char save whose hero payload decoded.
    pub fn char_save(&self) -> Option<&CharSave> {
        self.char.as_ref()
    }

    /// The map save's save-info view, when present.
    pub fn map_info(&self) -> Option<&MapInfo> {
        self.map_info.as_ref()
    }

    /// The map save's `0x1C` name, when present.
    pub fn map_name(&self) -> Option<&crate::mapinfo::SaveName> {
        self.map_name.as_ref()
    }

    /// The GD state block, verbatim, as the closed 128×128×3 display export.
    ///
    /// `None` when the save stored no frame (`gdX = gdY = 0`), which three retail map saves
    /// do (D21b, [`MapInfo::parse`]). That `None` is the file's own answer, not "an empty
    /// block": [`SaveFile::display_export`] turns it into a `0 × 0` view.
    pub fn gd_state_view(&self) -> Option<&[u8; GD_STATE_BYTES]> {
        self.map_info.as_ref().and_then(|m| m.gd_state.as_deref())
    }

    /// The `0x2F` block typed as what it is: a 128 × 128 downsampled frame of the scene,
    /// lanes Blue/Green/Red ([`crate::display_export`]).
    ///
    /// This is the same bytes as [`SaveFile::gd_state_view`] with the picture semantics
    /// attached; it is **not** a state grid and nothing reconstructs world state from it.
    /// A save that captured no frame yields [`DisplayExport::empty`] — `0 × 0`, no bytes.
    pub fn display_export(&self) -> Option<DisplayExport<'_>> {
        self.map_info.as_ref().map(MapInfo::display_export)
    }

    /// Every `0x1A` slot-0 GD main lane in this save's nested containers, decoded.
    ///
    /// The lane is the `{u16 FlagBits, u16 Sector, u8 PathBits}` grid ([`crate::gd`]); a
    /// map save carries one per map container it holds (nine on the golden save, one per
    /// visited map). Containers whose nested ChunkFile or whose lane does not close are
    /// **skipped**: this is a diagnostic view, not the load path, and the payloads stay in
    /// the file either way. `Vec::new()` for a char save.
    pub fn gd_main_lanes(&self) -> Vec<GdMainLane> {
        self.gd_map_views()
            .into_iter()
            .filter_map(|view| view.lane)
            .collect()
    }

    /// Every per-map GD container in this save, with the lane it holds and the two references
    /// the `Figure` lane is measured against.
    ///
    /// A container is reported even when it holds no lane that closes, so "no lane" and
    /// "no container" stay different answers. [`crate::gd::unit_record_cells`] is `None` for
    /// a unit-record stream whose record size this crate does not decode; the *count* is
    /// still reported, because it is the bound the `Figure` lane was verified against
    /// (`evidence/wave-w-11-gdstate.md` §2–§3).
    pub fn gd_map_views(&self) -> Vec<GdMapView> {
        let mut views = Vec::new();
        for chunk in self.chunks.iter().filter(|c| c.base_id == CHUNK_MAP_NESTED) {
            let Some(at) = sf_io::chunkfile::nested_container_offset(&chunk.payload) else {
                continue;
            };
            let Some(inner) = chunk.payload.get(at..) else {
                continue;
            };
            let Ok(container) = ChunkFile::parse(inner) else {
                continue;
            };
            let mut view = GdMapView {
                chunk_id: chunk.id,
                slot: chunk.slot,
                map_path: None,
                lane: None,
                unit_records: None,
                unit_record_cells: None,
            };
            for (index, descriptor) in container.chunks().iter().enumerate() {
                let Ok(payload) = container.payload_at(index, inner) else {
                    continue;
                };
                match (descriptor.base_id(), descriptor.slot()) {
                    (CHUNK_MAP_PATH, 0) if view.map_path.is_none() => {
                        view.map_path = wstr_text(&payload);
                    }
                    (crate::gd::GD_MAIN_CHUNK_ID, crate::gd::GD_MAIN_SLOT)
                        if view.lane.is_none() =>
                    {
                        view.lane = GdMainLane::from_payload(payload).ok();
                    }
                    (crate::gd::GD_UNIT_RECORD_CHUNK_ID, _) if view.unit_records.is_none() => {
                        view.unit_records = crate::gd::unit_record_count(&payload);
                        view.unit_record_cells = crate::gd::unit_record_cells(&payload);
                    }
                    _ => {}
                }
            }
            views.push(view);
        }
        views
    }

    /// The **region tree** (`0x34`) of one map container, decoded on demand.
    ///
    /// The tree is the largest structured thing a map save holds - **1.98 GB** across the
    /// wide retail population - so it is decoded per container and never held for the whole
    /// file. `chunk_id` is the outer `0x24` chunk's full id word, as
    /// [`SaveFile::gd_map_views`] reports it. `None` when the container holds no `0x34`
    /// chunk or the chunk does not decode.
    pub fn gd_offsets_lane(&self, chunk_id: u32) -> Option<crate::gdoffsets::GdOffsetsLane> {
        let chunk = self
            .chunks
            .iter()
            .find(|c| c.id == chunk_id && c.base_id == CHUNK_MAP_NESTED)?;
        let at = sf_io::chunkfile::nested_container_offset(&chunk.payload)?;
        let inner = chunk.payload.get(at..)?;
        let container = ChunkFile::parse(inner).ok()?;
        let index = container
            .chunks()
            .iter()
            .position(|d| d.base_id() == crate::gdoffsets::GD_OFFSETS_CHUNK_ID)?;
        let payload = container.payload_at(index, inner).ok()?;
        crate::gdoffsets::GdOffsetsLane::decode(&payload).ok()
    }

    /// The **fog-of-war overlay** (`0x0FA2`, `CDrwUnexplored`) of one map container, decoded
    /// on demand.
    ///
    /// It is the largest structure a save holds - **2.86 GB** across the wide retail
    /// population - and it is a **fixed 4 MiB body of four 1024 x 1024 planes** plus a
    /// 30-byte fixed header and five lists ([`crate::gdraster::GdUnexplored`]). It is decoded
    /// per container and never held for the whole file. `chunk_id` is the outer `0x24`
    /// chunk's full id word, as [`SaveFile::gd_map_views`] reports it. `None` when the
    /// container holds no `0x0FA2` chunk or the chunk does not decode.
    pub fn gd_raster(&self, chunk_id: u32) -> Option<crate::gdraster::GdUnexplored> {
        let chunk = self
            .chunks
            .iter()
            .find(|c| c.id == chunk_id && c.base_id == CHUNK_MAP_NESTED)?;
        let at = sf_io::chunkfile::nested_container_offset(&chunk.payload)?;
        let inner = chunk.payload.get(at..)?;
        let container = ChunkFile::parse(inner).ok()?;
        let index = container
            .chunks()
            .iter()
            .position(|d| d.base_id() == crate::gdraster::GD_RASTER_CHUNK_ID)?;
        let payload = container.payload_at(index, inner).ok()?;
        crate::gdraster::GdRaster::decode(&payload).ok()
    }

    /// The **state-machine table** (`0x1770`) of one map container, decoded on demand.
    ///
    /// It is the last large save payload whose record layout was open: **1.07 GB** over the
    /// wide retail population, 9,876,673 strings. The layout is the engine's own reader
    /// (`0x8CFA10`) and writer (`0x8D1280`): `u32 count`, then `count x { u32 id, three u32,
    /// state machine }` — every field of [`crate::gdstates::GdStateMachineTable`].
    ///
    /// `chunk_id` is the outer `0x24` chunk's full id word, as [`SaveFile::gd_map_views`]
    /// reports it. `None` when the container holds no `0x1770` chunk. The inner `Result` is
    /// the decode outcome: a chunk of another version is **refused by version name** — the
    /// two version-7 chunks of the wide population are a different reader path — and a
    /// version-13 payload that does not end exactly at its last action is refused with the
    /// trailing byte count.
    pub fn gd_state_machines(
        &self,
        chunk_id: u32,
    ) -> Option<R<crate::gdstates::GdStateMachineTable>> {
        let chunk = self
            .chunks
            .iter()
            .find(|c| c.id == chunk_id && c.base_id == CHUNK_MAP_NESTED)?;
        let at = sf_io::chunkfile::nested_container_offset(&chunk.payload)?;
        let inner = chunk.payload.get(at..)?;
        let container = ChunkFile::parse(inner).ok()?;
        let index = container
            .chunks()
            .iter()
            .position(|d| d.base_id() == crate::gdstates::GD_STATE_MACHINES_CHUNK_ID)?;
        let payload = container.payload_at(index, inner).ok()?;
        let version = container
            .chunks()
            .get(index)
            .map(|d| d.version)
            .unwrap_or(crate::gdstates::GD_STATE_MACHINES_VERSION);
        Some(crate::gdstates::GdStateMachineTable::decode(
            &payload, version,
        ))
    }

    /// The player database, when this map save holds one in any `0x24`-family container.    ///
    /// This is a **view**, decoded on demand from the chunk's stored payload; the coverage
    /// map keeps the `0x24` payload opaque (`playerdb` module docs). `None` when the file is
    /// not a map save, holds no `0x24`-family chunk, or none of them carries a decodable
    /// `InventoryEquip` chunk.
    ///
    /// **The slot number is not the role.** The crate corpus's campaign save holds the player
    /// DB in slot 0 and its eight map containers in slots 1..8, but two saves of the wider
    /// retail population (`MicRaving~AUTOSAVE.sav` on `Campaign\018_farlorns_hope` and
    /// `CAMPAIGN3\Test~AUTOSAVE.sav`) hold the map container in slot 0 and the DB in slot 1.
    /// So the container that holds the engine's `0x07D7 InventoryEquip` table is the player
    /// DB, whichever slot it sits in — the same content-not-label rule the class decision uses
    /// (`evidence/wave-ai-05-savecontract.md` §2).
    pub fn player_db(&self) -> Option<PlayerDb> {
        self.chunks
            .iter()
            .enumerate()
            .filter(|(_, chunk)| chunk.base_id == CHUNK_MAP_NESTED)
            .find_map(|(index, chunk)| PlayerDb::parse(index, chunk.id, &chunk.payload).ok())
    }

    /// Every chunk occurrence in this save's whole container tree, labelled with what this
    /// crate knows about it ([`crate::variables`]).
    ///
    /// D21c's "every variable is parsed, and an unknown one is labelled rather than dropped"
    /// is this measurement: the file's own chunks plus every chunk of every confirmed nested
    /// container, with the ones whose semantics this crate cannot interpret carried as
    /// [`crate::VariableSemantics::Unknown`] and their lengths recorded.
    pub fn variables(&self) -> crate::variables::VariableCensus {
        crate::variables::census(self)
    }

    /// The first chunk matching `(base_id, slot)`, with any version.
    pub fn chunk(&self, base_id: u16, slot: u16) -> Option<&SaveChunk> {
        self.chunks
            .iter()
            .find(|c| c.base_id == base_id && c.slot == slot)
    }

    /// The index of the first chunk matching `(base_id, slot)`, with any version.
    pub fn chunk_index(&self, base_id: u16, slot: u16) -> Option<usize> {
        self.chunks
            .iter()
            .position(|c| c.base_id == base_id && c.slot == slot)
    }

    /// The stored (on-disk) payload of the chunk at `index`, recovered from `raw`.
    pub fn stored_payload(&self, index: usize) -> R<&[u8]> {
        let descriptor = self.chunks.get(index).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context(format!(
                "no chunk at index {index} ({} chunks)",
                self.chunks.len()
            ))
        })?;
        let start = descriptor.payload_offset;
        let end = start
            .checked_add(usize::try_from(descriptor.data_size).unwrap_or(usize::MAX))
            .ok_or_else(|| {
                Error::new(ErrorKind::Parse).context(format!(
                    "chunk 0x{:08x} payload offset overflowed",
                    descriptor.id
                ))
            })?;
        self.raw.get(start..end).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context(format!(
                "chunk 0x{:08x} payload [0x{start:x}..0x{end:x}) is outside the {} bytes \
                     of the source",
                descriptor.id,
                self.raw.len()
            ))
        })
    }

    /// Re-emit the container byte for byte.
    ///
    /// This is the writer rule's proof: the header, every descriptor and every **stored**
    /// payload (original zlib streams included) are copied from the source, so the output
    /// equals the input. The corpus test asserts it on every file it can read.
    pub fn reseal(&self) -> R<Vec<u8>> {
        let out = self.reseal_with(None)?;
        if out.len() != self.raw.len() {
            return Err(Error::new(ErrorKind::Parse)
                .context(format!(
                    "reseal produced {} bytes, the source is {}",
                    out.len(),
                    self.raw.len()
                ))
                .context("the re-emitted container does not match the source length"));
        }
        Ok(out)
    }

    /// Write the save back with a typed edit to the hero block.
    ///
    /// Exactly one chunk is recomputed: the `0x1B59` payload is decoded, the patched hero
    /// block is written into a copy of it, and the payload is re-encoded with the same
    /// compression as the source chunk. Every other chunk's stored bytes are copied
    /// verbatim, so a diff against the source can only fall inside
    /// [`HeroPatch::touched`] (in the decoded payload) plus that one chunk's descriptor
    /// and zlib stream. A save that is not a char save is refused, not coerced.
    pub fn write_with_hero(&self, changes: &crate::charsave::HeroPatch) -> R<Vec<u8>> {
        let Some(cs) = self.char.as_ref() else {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "not a char save (kind {}): there is no 0x1B59 hero block to patch",
                self.kind.label()
            )));
        };
        let mut payload = cs.payload.clone();
        let hero_at = cs.offsets.hero_at;
        let hero_end = hero_at.saturating_add(HERO_BLOCK_BYTES);
        let block = payload.get_mut(hero_at..hero_end).ok_or_else(|| {
            Error::new(ErrorKind::Parse)
                .context("the hero block no longer fits the payload it was parsed from")
        })?;
        let mut hero = cs.hero.raw;
        let _ = changes.apply(&mut hero);
        block.copy_from_slice(&hero);
        let index = cs.offsets.chunk_index;
        let mut container = ChunkFile::parse(&self.raw)?;
        let stored = container.set_payload(index, &payload)?;
        self.reseal_with(Some((index, stored)))
    }

    /// Write the save back with a typed edit to one player-DB `InventoryEquip` record.
    ///
    /// Exactly one **outer** chunk is recomputed: the slot-0 `0x24` chunk. Inside it, one
    /// **inner** chunk is recomputed: the `0x07D7` `InventoryEquip` payload, whose
    /// `u16` item id at `record × 11 + 6` is written from `edit`. Every other inner chunk is
    /// copied verbatim (its original zlib stream included) and the name prefix before the
    /// nested container is copied verbatim, so the diff against the source falls inside:
    ///
    /// * the two bytes `[record × 11 + 6, record × 11 + 8)` of the decoded `InventoryEquip`
    ///   payload;
    /// * that inner chunk's 16-byte descriptor and its re-compressed stored payload;
    /// * the outer `0x24` chunk's 16-byte descriptor and its stored payload.
    ///
    /// A save that is not a map save, or whose player database does not decode, or whose
    /// record index is out of range, is refused with a reason — never coerced.
    pub fn write_with_inventory_equip(&self, edit: &InventoryEquipEdit) -> R<Vec<u8>> {
        if self.kind != SaveKind::Map {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "not a map save (kind {}): there is no player-DB InventoryEquip to edit",
                self.kind.label()
            )));
        }
        let db = self.player_db().ok_or_else(|| {
            Error::new(ErrorKind::Unsupported)
                .context("the map save carries no decodable player-DB InventoryEquip chunk")
        })?;
        let outer_index = db.outer_chunk_index;
        let outer = self.chunks.get(outer_index).ok_or_else(|| {
            Error::new(ErrorKind::Internal).context("the player-DB chunk index vanished")
        })?;
        if edit.record >= db.records.len() {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "InventoryEquip record {} is out of range: the chunk holds {} records",
                edit.record,
                db.records.len()
            )));
        }

        // Copy the inner container out of the outer payload, then rebuild it with the one
        // edited chunk re-encoded. The prefix before `nested_at` is not touched at all.
        let inner: Vec<u8> = outer
            .payload
            .get(db.nested_at..)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| {
                Error::new(ErrorKind::Parse).context(format!(
                    "chunk 0x{:08x}: nested offset {} is outside the {}-byte payload",
                    outer.id,
                    db.nested_at,
                    outer.payload.len()
                ))
            })?;
        let mut container = ChunkFile::parse(&inner)?;
        let mut equip = container.payload_at(db.equip_chunk_index, &inner)?;
        let at = edit
            .record
            .saturating_mul(INVENTORY_RECORD_BYTES)
            .saturating_add(INV_ITEM_ID_OFFSET);
        let to = at.saturating_add(2);
        if to > equip.len() {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "InventoryEquip record {} item-id field [{at}..{to}) is outside the {}-byte \
                 payload",
                edit.record,
                equip.len()
            )));
        }
        let slot = equip.get_mut(at..to).ok_or_else(|| {
            Error::new(ErrorKind::Internal).context("the checked item-id range vanished")
        })?;
        slot.copy_from_slice(&edit.item_id.to_le_bytes());

        let stored_equip = container.set_payload(db.equip_chunk_index, &equip)?;
        let mut stored: Vec<Vec<u8>> = Vec::with_capacity(container.len());
        for index in 0..container.len() {
            if index == db.equip_chunk_index {
                stored.push(stored_equip.clone());
                continue;
            }
            let descriptor = container.descriptor(index).ok_or_else(|| {
                Error::new(ErrorKind::Internal).context("an inner chunk descriptor vanished")
            })?;
            stored.push(container.stored_payload(descriptor, &inner)?);
        }
        let rebuilt_inner = container.write(&stored);

        let mut new_outer = outer
            .payload
            .get(..db.nested_at)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| {
                Error::new(ErrorKind::Parse).context("the player-DB prefix is out of range")
            })?;
        new_outer.extend_from_slice(&rebuilt_inner);

        let mut outer_container = ChunkFile::parse(&self.raw)?;
        let stored_outer = outer_container.set_payload(outer_index, &new_outer)?;
        // The map edit changes the outer chunk's **decoded** length (the inner InventoryEquip
        // chunk is re-compressed), so its `decompressedSize` word must be re-emitted too.
        // `reseal_with` re-parses `raw` and would keep the source's stale size word, so the
        // container mutated above is written directly; every other chunk is copied verbatim.
        let mut stored: Vec<Vec<u8>> = Vec::with_capacity(self.chunks.len());
        for index in 0..self.chunks.len() {
            if index == outer_index {
                stored.push(stored_outer.clone());
                continue;
            }
            stored.push(self.stored_payload(index)?.to_vec());
        }
        Ok(outer_container.write(&stored))
    }

    /// Write the save back with a typed edit to one save-info equipment slot.
    ///
    /// Exactly one chunk is recomputed: the `0x2F` save-info payload, of which the two bytes
    /// `[equipment_at + slot × 2, + 2)` are written from `edit`. Every other chunk's stored
    /// bytes are copied verbatim, so the diff against the source is:
    ///
    /// * the two bytes of the edited slot inside the decoded `0x2F` payload;
    /// * that chunk's 16-byte descriptor and stored payload — in the retail corpus the chunk
    ///   is **stored uncompressed**, so in practice the descriptor is identical too and the
    ///   whole file keeps its length.
    ///
    /// A save that is not a map save, carries no save-info chunk, or names a slot outside
    /// `0..16` is refused with a reason — never coerced.
    ///
    /// The field is the saving figure's equipment word (`SF_FigRecord + 0x96 + slot × 2`);
    /// editing it does not touch the figure record itself, which lives in the nested GD
    /// container and is preserved verbatim. That divergence — save-info says one item, the
    /// world's figure record says another — is *why* this writer is documented as an edit of
    /// the save-info copy and not as an equipment change.
    pub fn write_with_equipment_item(&self, edit: &EquipmentEdit) -> R<Vec<u8>> {
        if self.kind != SaveKind::Map {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "not a map save (kind {}): there is no 0x2F save-info equipment array to \
                 edit",
                self.kind.label()
            )));
        }
        let info = self.map_info.as_ref().ok_or_else(|| {
            Error::new(ErrorKind::Unsupported)
                .context("the map save carries no decodable 0x2F save-info chunk")
        })?;
        let index = self.chunk_index(CHUNK_MAP_INFO as u16, 0).ok_or_else(|| {
            Error::new(ErrorKind::Internal).context("the save-info chunk index vanished")
        })?;
        let chunk = self.chunks.get(index).ok_or_else(|| {
            Error::new(ErrorKind::Internal).context("the save-info chunk vanished")
        })?;
        if edit.slot >= EQUIPMENT_SLOT_COUNT {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "equipment slot {} is out of range: the save-info array holds \
                 {EQUIPMENT_SLOT_COUNT} slots",
                edit.slot
            )));
        }
        let mut payload = chunk.payload.clone();
        let payload_len = payload.len();
        let (at, len) = edit.touched(info.equipment_at);
        let to = at.saturating_add(len);
        let span = payload.get_mut(at..to).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context(format!(
                "the equipment slot [{at}..{to}) is outside the {payload_len}-byte save-info \
                 payload"
            ))
        })?;
        span.copy_from_slice(&edit.item_id.to_le_bytes());
        let mut container = ChunkFile::parse(&self.raw)?;
        let stored = container.set_payload(index, &payload)?;
        self.reseal_with(Some((index, stored)))
    }

    /// Re-emit the container, substituting the stored payload of one chunk.
    fn reseal_with(&self, replacement: Option<(usize, Vec<u8>)>) -> R<Vec<u8>> {
        let container = ChunkFile::parse(&self.raw)?;
        let count = container.len();
        let mut stored_payloads: Vec<Vec<u8>> = Vec::with_capacity(count);
        for index in 0..count {
            if let Some((at, bytes)) = &replacement {
                if *at == index {
                    stored_payloads.push(bytes.clone());
                    continue;
                }
            }
            stored_payloads.push(self.stored_payload(index)?.to_vec());
        }
        Ok(container.write(&stored_payloads))
    }

    /// The per-chunk coverage tally: typed bytes, unknown bytes and whether the partition
    /// is exact. This is the acceptance's preservation diff report as a measurement.
    pub fn coverage_report(&self) -> Vec<crate::coverage::CoverageRow> {
        let mut ids: Vec<u32> = self.chunks.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.iter()
            .filter_map(|id| {
                let len = self
                    .chunks
                    .iter()
                    .find(|c| c.id == *id)
                    .map(|c| c.payload.len())?;
                Some(crate::coverage::tally(&self.coverage, *id, len))
            })
            .collect()
    }

    /// Total typed and total unknown bytes across every chunk, for the headline ratio.
    pub fn coverage_totals(&self) -> (u64, u64) {
        let mut typed = 0u64;
        let mut unknown = 0u64;
        for row in self.coverage_report() {
            typed = typed.saturating_add(row.typed_bytes as u64);
            unknown = unknown.saturating_add(row.unknown_bytes as u64);
        }
        (typed, unknown)
    }

    /// Whether every chunk's coverage partition is exact (no gap, no overlap).
    pub fn coverage_is_exact(&self) -> bool {
        self.coverage_report().iter().all(|r| r.exact)
    }

    /// The number of item records, or `None` for a save that is not a decoded char save.
    pub fn item_count(&self) -> Option<usize> {
        self.char.as_ref().map(CharSave::item_count)
    }

    /// `true` when the header word agrees with the class the inventory decided.
    ///
    /// This is the check that would have been the naive classifier, kept as a *measurement*
    /// so the corpus can report how often the header word and the inventory agree.
    pub fn header_word_matches_class(&self) -> bool {
        match self.kind {
            SaveKind::Char => self.header.y == 0xA1,
            SaveKind::Map => matches!(self.header.y, 0x6E | 0x9A | 0xA1),
            SaveKind::Unknown => false,
        }
    }
}
