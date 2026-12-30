// SPDX-License-Identifier: GPL-3.0-or-later
//! A save for a world that has no source save (SAVE-01-T3): the outer container, the platform
//! dump of the current map and `DB.sav`, built chunk by chunk in the retail layout.
//!
//! [`SaveSession::save`](crate::SaveSession::save) edits a loaded retail save and carries every
//! chunk the world does not model. A fresh campaign has no such file, so this module writes every
//! chunk the engine writes for a freshly loaded map, from three sources:
//!
//! * the **world** (cells, figures, tick and random stream) - the same payloads the edit path writes;
//! * the **retail map** and `GameData.cff` (objects, buildings, their resource data, the coarse
//!   node graph, the tile lists) - derived by the rules recorded in SAVE-01-T3;
//! * **defaults** - what the engine holds for a campaign that has just started, for state the
//!   world does not model yet (players, fog, effects, the player database). Where another module
//!   models a chunk (the script state machines, the script variables), it hands the payload in
//!   through [`Overrides`] and the default is not written.
//!
//! [`compare_saves`] lines a written save up with a reference save chunk by chunk.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use sf_data::Database;
use sf_game::footprint::{mask_bits, FootprintCatalog};
use sf_game::quad::QuadTree;
use sf_game::savegame::{self, Carry};
use sf_game::{Cell, World};
use sf_map::MapDocument;

use crate::camera;
use crate::figrecord::EngineDefaults;
use crate::lootsave;
use sf_save::gdraster::GdUnexploredHeader;
use sf_save::SaveFile;

use crate::SaveGameError;

// ---------------------------------------------------------------------------
// the container
// ---------------------------------------------------------------------------

/// The container magic (`12 DD 72 DD`).
const MAGIC: u32 = 0xDD72_DD12;
/// The container version the writer produces (16-byte descriptors).
const CONTAINER_VERSION: u32 = 3;
/// The `Y` header word: the build number the engine writes (SAVE-01-02).
const BUILD_WORD: u32 = 0xA1;
/// Bytes of the file-name field that opens a `0x24` payload (SAVE-01-05).
const NAME_FIELD: usize = 63;

/// One chunk to write: the id with its slot and version, and the decoded payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkOut {
    pub id: u16,
    pub slot: u16,
    pub version: u16,
    pub payload: Vec<u8>,
}

impl ChunkOut {
    pub(crate) fn new(id: u16, version: u16, payload: Vec<u8>) -> Self {
        Self {
            id,
            slot: 0,
            version,
            payload,
        }
    }

    fn slotted(id: u16, slot: u16, version: u16, payload: Vec<u8>) -> Self {
        Self {
            id,
            slot,
            version,
            payload,
        }
    }
}

/// Payloads another module supplies instead of the defaults, keyed by `(id, slot)`. A key that
/// the chunk table already has replaces that chunk; any other key is appended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    /// Chunks of the platform dump (for example `0x1770`, the script state machines).
    pub dump: Vec<ChunkOut>,
    /// Chunks of `DB.sav` (for example `0x7F5`, the script variables).
    pub db: Vec<ChunkOut>,
    /// The save-info chunk's screenshot: 128 x 128 BGR bytes (49,152), SAVE-01 0x2F. None
    /// writes the empty frame (0 x 0), which the retail save path also writes (D21b).
    pub frame: Option<Vec<u8>>,
    /// The prologue game's created hero (SAVE-01-T17): the application's own record of its
    /// `AvatarChoice`, carried in the extras image so a save on the prologue's map can hand it
    /// over after a load (PLAY-01-17).
    pub prologue: Option<Vec<u8>>,
    /// The running match's computer seats (SAVE-01-T19): the application's own record of their
    /// decision state, carried in the extras image so a loaded seat continues its match.
    pub seats: Option<Vec<u8>>,
    /// The player's control groups (SAVE-01-T50): the application's own record, carried in the
    /// extras image (version 16).
    pub groups: Option<Vec<u8>>,
    /// The live camera's block (chunk `0xFA1`, CAM-01-10), encoded by
    /// [`crate::camera::CameraSave::encode`]. None keeps the default block (the retail start
    /// save's view), which a writer without a camera — a test or a headless tool — writes.
    pub camera: Option<Vec<u8>>,
    /// The player's selection and six control groups as the engine's own chunks carry them
    /// (`0x1388` v2 slot 0, `0x1389` v1 slots 1..=7; SAVE-01-T61). None keeps the empty lists of
    /// the start save.
    pub ui: Option<crate::retailselect::UiChunks>,
}

fn zlib(data: &[u8]) -> Result<Vec<u8>, SaveGameError> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data)
        .map_err(|e| SaveGameError::Container(format!("zlib: {e}")))?;
    enc.finish()
        .map_err(|e| SaveGameError::Container(format!("zlib: {e}")))
}

/// A ChunkFile: header `X = 1`, `Y = 0xA1`, one 16-byte descriptor per chunk, then the payloads.
/// `compressed` chunks are zlib streams; `decompressedSize` is the payload size either way.
pub(crate) fn container(chunks: &[ChunkOut], compressed: bool) -> Result<Vec<u8>, SaveGameError> {
    let mut out = Vec::new();
    for word in [MAGIC, CONTAINER_VERSION, 1, BUILD_WORD, 0] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for c in chunks {
        let stored = if compressed {
            zlib(&c.payload)?
        } else {
            c.payload.clone()
        };
        let word = (u32::from(c.slot) << 16) | u32::from(c.id);
        let size = u32::try_from(stored.len())
            .map_err(|_| SaveGameError::Container("a chunk is larger than 4 GiB".into()))?;
        // Raw chunks repeat their size in the second size word, as the engine writes them.
        let inflated = u32::try_from(c.payload.len())
            .map_err(|_| SaveGameError::Container("a chunk is larger than 4 GiB".into()))?;
        out.extend_from_slice(&word.to_le_bytes());
        out.extend_from_slice(&u16::from(compressed).to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&c.version.to_le_bytes());
        out.extend_from_slice(&inflated.to_le_bytes());
        out.extend_from_slice(&stored);
    }
    Ok(out)
}

/// Apply [`Overrides`] to a chunk table.
fn overlay(mut table: Vec<ChunkOut>, extra: &[ChunkOut]) -> Vec<ChunkOut> {
    for e in extra {
        match table.iter_mut().find(|c| c.id == e.id && c.slot == e.slot) {
            Some(c) => *c = e.clone(),
            None => table.push(e.clone()),
        }
    }
    table
}

// ---------------------------------------------------------------------------
// byte helpers
// ---------------------------------------------------------------------------

/// A growing little-endian buffer.
#[derive(Default)]
struct Wr(Vec<u8>);

impl Wr {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(v);
        self
    }
    /// A saved string: `u32` unit count, then the UTF-16LE units.
    fn wstr(&mut self, s: &str) -> &mut Self {
        let units: Vec<u16> = s.encode_utf16().collect();
        self.u32(units.len() as u32);
        for u in units {
            self.u16(u);
        }
        self
    }
    fn zeros(&mut self, n: usize) -> &mut Self {
        self.0.resize(self.0.len() + n, 0);
        self
    }
}

fn le16(p: &[u8], at: usize) -> Option<u16> {
    let b = p.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
}

/// A hex literal (spaces allowed) as bytes. The constants below are short format defaults.
fn hex(s: &str) -> Vec<u8> {
    let mut digits = s.bytes().filter_map(|b| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    });
    let mut out = Vec::new();
    while let (Some(hi), Some(lo)) = (digits.next(), digits.next()) {
        out.push((hi << 4) | lo);
    }
    out
}

// ---------------------------------------------------------------------------
// what a fresh save is told
// ---------------------------------------------------------------------------

/// What the save needs to know besides the world.
#[derive(Clone, Debug)]
pub struct FreshSpec {
    /// The hero's name (the player name of the save file).
    pub player: String,
    /// The map as the dump names it: `map\Campaign\000_Greyfell.map`.
    pub map_path: String,
    /// The save label (`QUICKSAVE`, `AUTOSAVE` or a typed name).
    pub label: String,
    /// Low 32 bits of the clock at save time.
    pub timestamp: u32,
    /// The avatar's figure handle, if the world has one.
    pub avatar: Option<u16>,
}

impl FreshSpec {
    /// `000_Greyfell.sav`: the platform dump's file name.
    pub fn dump_name(&self) -> String {
        let stem = self
            .map_path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&self.map_path);
        let stem = stem.strip_suffix(".map").unwrap_or(stem);
        format!("{stem}.sav")
    }

    /// `Campaign\000_Greyfell`: the map path as the save-info chunk spells it.
    pub fn short_map_path(&self) -> String {
        let p = self.map_path.replace('/', "\\");
        let p = p
            .strip_prefix("map\\")
            .or_else(|| p.strip_prefix("Map\\"))
            .unwrap_or(&p);
        p.strip_suffix(".map").unwrap_or(p).to_string()
    }
}

/// The retail spelling of a map file's path: `map\<campaign folder>\<file>`, taken from the last
/// `map` directory in the path. A path with no `map` directory falls back to
/// `map\Campaign\<file>`.
pub fn retail_map_path(path: &std::path::Path) -> String {
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if let Some(at) = parts.iter().rposition(|p| p.eq_ignore_ascii_case("map")) {
        if let Some(rest) = parts.get(at + 1..) {
            if rest.len() >= 2 {
                // The install's folders are lower case (`map\campaign\`); the engine writes the
                // campaign folders capitalised (`Campaign`, `Campaign3`) in every retail save.
                let mut rest = rest.to_vec();
                if let Some(first) = rest.first_mut() {
                    let lower = first.to_ascii_lowercase();
                    if let Some(tail) = lower.strip_prefix("campaign") {
                        *first = format!("Campaign{tail}");
                    }
                }
                return format!("map\\{}", rest.join("\\"));
            }
        }
    }
    let file = parts.last().cloned().unwrap_or_default();
    format!("map\\Campaign\\{file}")
}

/// Everything the chunk builders read.
pub struct FreshInputs<'a> {
    pub world: &'a World,
    pub doc: &'a MapDocument,
    /// `GameData.cff`, for the building and object tables. Without it buildings and resource
    /// data fall back to what the map alone says.
    pub database: Option<&'a Database>,
    pub spec: &'a FreshSpec,
}

// ---------------------------------------------------------------------------
// defaults: what a campaign that has just started holds
// ---------------------------------------------------------------------------

/// Chunk `0xFA0` (568 bytes): the same in every retail save measured (T-001 start, levelup and a
/// campaign-3 dump), so it is a constant of the engine, not map state.
const CHUNK_FA0: &str = concat!(
    "000000000a000000000000006f1283bacdcc4cbd0000a0409696e1ff5a5a5aff",
    "000000ffa0b4ffff8382023f8382023f8382023fa1a0a03da1a0a03d00000000",
    "0a000000000000c0cdcc4cbf0000a040ffffb4ff5a5a5aff282e50ffa0b4ffff",
    "f3f0f03ef3f0f03ef3f0f03e0000803f0000803fb5b4343f2d0000009a9999be",
    "000080bf00000040ffffdcff8282beff1f46b3ff96c8ffff8382023f8382023f",
    "bfbe3e3f0000803f0000803f9796163f5a000000cdcc4cbd000080bf0000803f",
    "ffffffff9696faff1f46b3ff96c8ffff9796163f9796163fbfbe3e3f0000803f",
    "0000803fbfbe3e3f910000009a9999be000080bf00000040ffffdcff8282beff",
    "1f46b3ff96c8ffff8382023f8382023fbfbe3e3f0000803f0000803f9796163f",
    "aa000000000000c0000080bf0000a040ff9664ff5a5a96ff323c50ff3c6496ff",
    "f3f0f03ef3f0f03ecac8483f0000803fcac8c83e00000000b400000000000000",
    "cdcc4cbe0000a040fa6464ff505050ff000000ff3c5078ff8382023f8382023f",
    "8382023ff3f0703ea1a0203da1a0203dbe000000000000c0cdcc4cbf0000a040",
    "5f5fffff3c3c64ff000000ff00001effa1a0a03ea1a0a03e8382023fcac8c83e",
    "f3f0f03e0000803f0e0100000ad723bc666666bf0000803f6464ffff0a0ac8ff",
    "000000ff00001efff3f0f03ef3f0f03e0000803ff3f0f03ef3f0f03e0000803f",
    "5e010000000000c0cdcc4cbf0000a0405f5fffff3c3c64ff000000ff00001eff",
    "a1a0a03ea1a0a03e8382023fcac8c83ef3f0f03e0000803f",
);
/// Chunk `0xFA1`: the camera's block (CAM-01-10). The default is the retail Greyfell start save's
/// view — target (93.26, 366.24, 0), yaw and roll 0, zoom step 2 — which is what a writer without a
/// camera has always written; the app supplies its live view through [`Overrides::camera`].
const CHUNK_FA1: &str = "00 e385ba42 0b1fb743 00000000 00000000 00000000 02";
/// Chunk `0x0D`: the node pool of a map nothing has walked on: two linked nodes.
const CHUNK_0D: &str = "020002000200 0100 000000000100 0200 000000000200";

/// The starter hero block (`SK_0701`, level 1) with the name field cleared: 212 bytes, SAVE-01-17.
const HERO_BLOCK_TAIL: &str = concat!(
    "3f000000450009013f0000003e00f90019002800190019001900190028001e00",
    "1e001e001e00640064006400070001070101ffffffffffffffffffffffffffff",
    "ffffffffffffffffffff01000000000000000000000000000000000000000000",
    "01000000000000000000000000000000000000000000000000000000000300",
);

/// The starter kit's item rows (SAVE-01-15): `{u32 100, u16 slot, u16 item, u16 1, u8 0}`.
fn item_row(slot: u16, item: u16) -> Vec<u8> {
    let mut w = Wr::default();
    w.u32(100).u16(slot).u16(item).u16(1).u8(0);
    w.0
}

/// The hero's equipment ids as the starter kit sets them (slot 1: 684, slot 2: 578).
const KIT_EQUIPMENT: [(u16, u16); 2] = [(1, 684), (2, 578)];

/// The 212-byte hero block of a level-1 starter hero named `name`. With `start`, the block is the
/// player database's live one (first word 100, the start position in both position triplets and
/// the flag at `+0xB5`); without, it is the copy kept in the game-start data (`0x1B58`).
pub fn starter_hero_block(name: &str, start: Option<(u16, u16)>) -> Vec<u8> {
    let mut w = Wr::default();
    w.u32(if start.is_some() { 100 } else { 0 }).u8(1);
    let mut units: Vec<u16> = name.encode_utf16().take(39).collect();
    units.resize(40, 0);
    for u in units {
        w.u16(u);
    }
    let mut tail = hex(HERO_BLOCK_TAIL);
    if let Some((x, y)) = start {
        // The two position triplets at +0x55 and +0x5D: `{u32 63, u16 x, u16 y}`.
        for at in [4usize, 12] {
            if let Some(dst) = tail.get_mut(at..at + 4) {
                let mut xy = [0u8; 4];
                xy[..2].copy_from_slice(&x.to_le_bytes());
                xy[2..].copy_from_slice(&y.to_le_bytes());
                dst.copy_from_slice(&xy);
            }
        }
        if let Some(b) = tail.get_mut(0xB5 - 0x55) {
            *b = 1;
        }
    } else {
        for b in tail.iter_mut().take(16) {
            *b = 0;
        }
        if let Some(b) = tail.get_mut(0xB5 - 0x55) {
            *b = 0;
        }
    }
    w.bytes(&tail);
    w.0
}

// ---------------------------------------------------------------------------
// the map's placements
// ---------------------------------------------------------------------------

/// The engine handle each of a map's world objects gets in the save (the object ids `place_objects`
/// hands out, in map order), parallel to `views.world_objects`; `None` for an object the save does
/// not place. A chest's loot store key (SAVE-01-T4) is its handle.
pub fn placed_object_handles(doc: &MapDocument) -> Vec<Option<u16>> {
    let mut next: u16 = 1;
    // One object per anchor (0x006C0260): a skipped record takes no id, as in `place_objects`.
    let mut anchors: BTreeSet<Cell> = BTreeSet::new();
    doc.views
        .world_objects
        .iter()
        .map(|o| {
            let cell = Cell::new(o.id_low, o.id_high);
            if !object_type_placed(o.object_type) || !anchors.insert(cell) {
                return None;
            }
            let id = next;
            next = next.saturating_add(1);
            Some(id)
        })
        .collect()
}

/// Whether the map's `0x1D` pass places an object of this type: the map object table's own rule
/// (`sf_game::footprint::world_object_placed`, the loader's filter 0x006C0260), so this writer
/// and the world can never number the map's objects differently. Portals come from their own
/// chunk (`0x23`, which the loader keeps in map order) and are added beside these rows.
fn object_type_placed(t: u16) -> bool {
    sf_game::footprint::world_object_placed(t)
}

/// The kind byte of a portal's resource-data entry.
const PORTAL_XDATA_KIND: u8 = 0x1F;

/// One object of the object table (SAVE-01-13, `GdObject`, 19 bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectRow {
    pub id: u16,
    pub kind: u16,
    pub x: u16,
    pub y: u16,
    pub data_packet: u16,
    pub angle: u16,
    pub flags: u8,
    pub rect: [u16; 4],
}

/// The resource-data entry (`0x18`) of an object type, 32 bytes.
fn xdata_entry(
    amount: u16,
    flagged: bool,
    extra: Option<u16>,
    portal_prop: Option<u16>,
) -> [u8; 32] {
    let mut e = [0u8; 32];
    let mut put = |at: usize, v: &[u8]| {
        if let Some(dst) = e.get_mut(at..at + v.len()) {
            dst.copy_from_slice(v);
        }
    };
    if let Some(prop) = portal_prop {
        put(4, &[PORTAL_XDATA_KIND]);
        put(10, &prop.to_le_bytes());
    } else if let Some(id) = extra {
        put(22, &0x17u16.to_le_bytes());
        put(24, &id.to_le_bytes());
    } else {
        put(4, &[0x0C, 0x0D]);
        if flagged {
            put(6, &[7]);
            put(14, &[0x64]);
        }
        put(10, &amount.to_le_bytes());
        put(12, &amount.to_le_bytes());
    }
    e
}

/// The object table, the resource-data entries and the ids of the map's special objects.
struct Placements {
    objects: Vec<ObjectRow>,
    xdata: BTreeMap<u16, [u8; 32]>,
    /// The id of the first `0x301` special: the player's start object.
    start_object: u16,
    /// `(object id, ResourceAmount)` of every object the regrowth map tracks.
    regrowing: Vec<(u16, u16)>,
    /// The world's regrowth fractions when it carries its own deposits (RTS-01-16); else the
    /// fractions follow from the step.
    fractions: Option<BTreeMap<u16, u16>>,
    /// The map's special objects (`0x301`, `0x303..=0x309`), each with a slot record in `0x33`.
    specials: Vec<SpecialSlot>,
}

/// A special object and what its slot record (`0x33`) starts from.
#[derive(Clone, Copy, Debug)]
struct SpecialSlot {
    id: u16,
    kind: u16,
    x: u16,
    y: u16,
    angle: u16,
    /// The map record's last byte (`0x1E` +8): how many figures the slot takes.
    capacity: u8,
}

fn object_table_row(db: Option<&Database>, kind: u16) -> (u8, u16) {
    let Some(row) = db
        .and_then(|d| d.table(2050))
        .and_then(|t| t.iter().find(|r| r.u16("ObjectID") == Some(kind)))
    else {
        return (0, 0);
    };
    (
        row.u8("Flags").unwrap_or(0),
        row.u16("ResourceAmount").unwrap_or(0),
    )
}

fn place_objects(
    doc: &MapDocument,
    db: Option<&Database>,
    catalog: Option<&FootprintCatalog>,
) -> Placements {
    let mut objects: Vec<ObjectRow> = Vec::new();
    let mut xdata: BTreeMap<u16, [u8; 32]> = BTreeMap::new();
    let mut next_id: u16 = 1;
    let mut next_packet: u16 = 1;
    let mut regrowing: Vec<(u16, u16)> = Vec::new();
    // The map loader refuses an anchor that already holds an object without giving out an id
    // (0x006C0260): the table's numbering skips such a record, as `MapObjectTable::from_map`
    // numbers it.
    let mut anchors: BTreeSet<sf_game::Cell> = BTreeSet::new();

    // Chunk 0x1D, in map order. The map record's fifth word (`v17`) is the object's script id.
    for o in &doc.views.world_objects {
        if !object_type_placed(o.object_type) {
            continue;
        }
        let cell = sf_game::Cell::new(o.id_low, o.id_high);
        if !anchors.insert(cell) {
            continue;
        }
        let id = next_id;
        next_id = next_id.saturating_add(1);
        let script_id = o.v17.map_or(0, |v| (v & 0xFFFF) as u16);
        let (table_flags, amount) = object_table_row(db, o.object_type);
        let mut row = ObjectRow {
            id,
            kind: o.object_type,
            x: o.id_low,
            y: o.id_high,
            data_packet: 0,
            angle: o.pos,
            flags: if table_flags & 0x80 != 0 { 4 } else { 0 },
            rect: footprint_rect(catalog, o.object_type, o.id_low, o.id_high, o.pos),
        };
        // Resource data: the small object types and the 0x6xx family whose table flags are 7
        // carry an entry; a map record with a script id carries one of its own. A kind the world
        // treats as a resource deposit carries one too (The Pit's 0x5xx trees: the engine's own
        // table gives every deposit an amount, SAVE-01-T16).
        let resource = table_flags & 7 == 7
            && (o.object_type < 0x300
                || (0x600..0x700).contains(&o.object_type)
                || regrows(o.object_type));
        if script_id != 0 {
            if table_flags & 7 == 7 {
                row.flags = 8;
            }
            row.data_packet = next_packet;
            xdata.insert(next_packet, xdata_entry(0, false, Some(script_id), None));
            next_packet = next_packet.saturating_add(1);
        } else if resource {
            row.data_packet = next_packet;
            xdata.insert(
                next_packet,
                xdata_entry(amount, (0x200..0x300).contains(&o.object_type), None, None),
            );
            next_packet = next_packet.saturating_add(1);
        }
        if regrows(o.object_type) {
            regrowing.push((id, amount));
        }
        objects.push(row);
    }

    // Chunk 0x23: the portals, object 0x30A with the map's property word as resource data.
    for p in &doc.views.portals {
        let cell = Cell::new(p.cell.x(), p.cell.y());
        if !anchors.insert(cell) {
            continue;
        }
        let id = next_id;
        next_id = next_id.saturating_add(1);
        xdata.insert(next_packet, xdata_entry(0, false, None, Some(p.prop)));
        objects.push(ObjectRow {
            id,
            kind: 0x30A,
            x: p.cell.x(),
            y: p.cell.y(),
            data_packet: next_packet,
            angle: p.x,
            flags: 0,
            rect: [0; 4],
        });
        next_packet = next_packet.saturating_add(1);
    }

    // Chunk 0x1E: the specials. The row's rect is the bounding box of the special's solid
    // footprint at its angle ([`footprint_rect`], the engine's 0x12 writer): the owner's retail
    // six-race save has 0x303 at 319 degrees as an 11x11, 0x309 at 0 as 9x8, 0x306 at 29 as 7x7
    // and 0x301 at 65 as a 1x2 — the catalog's rotated solid mask every time (the corpus test
    // `sf-game/tests/monument_data.rs` checks ten of them). Without footprint tables the estimate
    // stands in (ours); it is not the engine's rule for any but the human monument at 45 degrees.
    let mut start_object = 0u16;
    let mut specials = Vec::new();
    for s in &doc.views.specials {
        let kind = s.object_id();
        // The engine's kinds, or a faction's monument in the mod range (RACE-NEW, FACTION-01).
        if !sf_game::rts::objects::special_kind(kind) {
            continue;
        }
        let (x, y, angle) = (s.id_low, s.id_high, s.x);
        let cell = Cell::new(x, y);
        if !anchors.insert(cell) {
            continue;
        }
        let id = next_id;
        next_id = next_id.saturating_add(1);
        if kind == 0x301 && start_object == 0 {
            start_object = id;
        }
        specials.push(SpecialSlot {
            id,
            kind,
            x,
            y,
            angle,
            capacity: s.y,
        });
        objects.push(ObjectRow {
            id,
            kind,
            x,
            y,
            data_packet: 0,
            angle,
            flags: 0,
            rect: {
                let exact = footprint_rect(catalog, kind, x, y, angle);
                if exact == [0; 4] {
                    special_rect_estimate(kind, x, y, angle)
                } else {
                    exact
                }
            },
        });
    }
    Placements {
        objects,
        xdata,
        start_object,
        regrowing,
        fractions: None,
        specials,
    }
}

/// Write the world's deposits over the map's (RTS-01-16): a deposit the world no longer holds
/// leaves the table and its resource data goes (0x006BFC50), every other deposit's resource data
/// takes its current amount (`0x0D`, entry `+12`) and a tree its size (`7`, `+14`), its row the
/// world's flag byte, and the regrowth map the world's fractions. Nothing changes for a world
/// without RTS objects. Returns the tree list (`0x1B`) to write.
fn carry_world_deposits(p: &mut Placements, world: &World) -> Vec<u8> {
    let objs = &world.rts.objects;
    if objs.used.is_empty() {
        return Vec::new();
    }
    let deposit = |kind: u16| sf_game::rts::Deposit::of_type(kind).is_some();
    let mut freed = Vec::new();
    p.objects.retain(|o| {
        let keep = !deposit(o.kind) || objs.resources.contains_key(&o.id);
        if !keep && o.data_packet != 0 {
            freed.push(o.data_packet);
        }
        keep
    });
    for packet in freed {
        p.xdata.remove(&packet);
    }
    for row in &mut p.objects {
        let Some(o) = objs.resources.get(&row.id) else {
            continue;
        };
        row.flags = o.flags;
        if let Some(e) = p.xdata.get_mut(&row.data_packet) {
            if e.get(5) == Some(&0x0D) {
                if let Some(d) = e.get_mut(12..14) {
                    d.copy_from_slice(&o.amount.to_le_bytes());
                }
            }
            if e.get(6) == Some(&7) {
                if let Some(d) = e.get_mut(14..16) {
                    d.copy_from_slice(&u16::from(o.size).to_le_bytes());
                }
            }
        }
    }
    p.regrowing
        .retain(|(id, _)| objs.resources.contains_key(id));
    p.fractions = Some(
        objs.resources
            .iter()
            .filter_map(|(id, o)| Some((*id, o.regrowth?)))
            .collect(),
    );
    crate::depositsave::write_trees(world)
}

/// Write the world's object table over the map-derived placements (SAVE-01-T3): the save
/// carries what the scripts made of the map's objects — a changed type or angle (`ChangeObject`),
/// a removed row (`RemoveObject`), a placed one (`SetObject`). A row the world still holds keeps
/// its derived bytes; when its type or facing changed, the flag byte and the rect follow the new
/// shape (the script id's packet stays). A row the world no longer holds leaves the table with
/// its resource data; a row the world added is derived like the map's (flag byte from the object
/// table, rect from the footprint, no packet). An unchanged world's rows are the derived ones
/// byte for byte. A world without an object table changes nothing.
fn carry_world_objects(
    p: &mut Placements,
    world: &World,
    db: Option<&Database>,
    catalog: Option<&FootprintCatalog>,
) {
    if world.map_objects.is_empty() {
        return;
    }
    // The same live rows the resave writer uses: every row the world's object table holds.
    let live = crate::objsave::live(world);
    let marks_known = world.map_objects.iter().any(|o| o.dialog);
    // The rows the world holds, the modelled fields written from it; a gone row and its packet
    // leave the table.
    let mut kept: Vec<ObjectRow> = Vec::with_capacity(p.objects.len());
    for row in &p.objects {
        let Some((kind, cell, angle)) = live.get(&row.id) else {
            if row.data_packet != 0 {
                p.xdata.remove(&row.data_packet);
            }
            continue;
        };
        let mut row = row.clone();
        if row.kind != *kind || row.angle != *angle || row.x != cell.x || row.y != cell.y {
            let (table_flags, _) = object_table_row(db, *kind);
            row.kind = *kind;
            row.x = cell.x;
            row.y = cell.y;
            row.angle = *angle;
            let script_id = world.map_objects.object(row.id).map_or(0, |o| o.script_id);
            row.flags = if table_flags & 0x80 != 0 { 4 } else { 0 };
            if script_id != 0 && table_flags & 7 == 7 {
                row.flags = 8;
            }
            row.rect = footprint_rect(catalog, *kind, cell.x, cell.y, *angle);
        }
        // Bit 8 is "the script registers a dialog" (CAMPAIGN-WALK-05 3). The derived rule above
        // is only a fit; once the script host has marked the world's objects, the marks decide.
        if marks_known {
            let dialog = world.map_objects.object(row.id).is_some_and(|o| o.dialog);
            row.flags = if dialog {
                row.flags | 8
            } else {
                row.flags & !8
            };
        }
        // A chest the world has rolled carries the world's loot mark (LOOT-01-10).
        if world.loot.chest_items(row.id).is_some() {
            row.flags = crate::objsave::loot_mark(row.flags, world.loot.chest_marked(row.id));
        }
        kept.push(row);
    }
    // The rows the world added (a script placement, a tree grown back 0x006C0560, a sown field
    // 0x006C0180): the flag byte and the rect follow the map's rules, and a deposit among them
    // takes a resource-data packet of the pool's next id (amount, max, size), as the engine's
    // object add 0x006C0260 gives every new object one.
    let known: BTreeSet<u16> = p.objects.iter().map(|o| o.id).collect();
    let mut next_packet = p.xdata.keys().max().copied().unwrap_or(0).saturating_add(1);
    for (id, (kind, cell, angle)) in &live {
        if known.contains(id) {
            continue;
        }
        let (table_flags, _) = object_table_row(db, *kind);
        // A deposit among them carries a resource-data packet, as the object add 0x006C0260 gives
        // every object one (amount, max, and a tree's size) - without it the deposit comes back
        // with amount 0.
        let data_packet = match world.rts.objects.resources.get(id) {
            Some(o) => {
                let packet = next_packet;
                p.xdata.insert(
                    packet,
                    crate::depositsave::deposit_packet(o.amount, o.max, o.size),
                );
                next_packet = next_packet.saturating_add(1);
                packet
            }
            None => 0,
        };
        kept.push(ObjectRow {
            id: *id,
            kind: *kind,
            x: cell.x,
            y: cell.y,
            data_packet,
            angle: *angle,
            flags: if table_flags & 0x80 != 0 { 4 } else { 0 },
            rect: footprint_rect(catalog, *kind, cell.x, cell.y, *angle),
        });
    }
    // The engine's writer walks its object array: the rows go out in id order.
    kept.sort_by_key(|o| o.id);
    p.objects = kept;
}

/// The rectangle an object with an outline covers: the bounding box of its solid cells and its
/// anchor (`x0, y0, x1, y1`). Types without an outline have none.
fn footprint_rect(
    catalog: Option<&FootprintCatalog>,
    kind: u16,
    x: u16,
    y: u16,
    angle: u16,
) -> [u16; 4] {
    let Some(shape) = catalog
        .and_then(|c| c.objects.get(&kind))
        .filter(|s| s.outline_count > 0 && s.flags & 1 == 0)
    else {
        return [0; 4];
    };
    let (mut x0, mut y0, mut x1, mut y1) = (0i32, 0i32, 0i32, 0i32);
    for (dx, dy, bits) in shape.mask(angle).cells() {
        if bits & mask_bits::SOLID != 0 {
            x0 = x0.min(dx);
            y0 = y0.min(dy);
            x1 = x1.max(dx);
            y1 = y1.max(dy);
        }
    }
    let abs = |base: u16, d: i32| u16::try_from(i32::from(base) + d).unwrap_or(base);
    [abs(x, x0), abs(y, y0), abs(x, x1), abs(y, y1)]
}

/// A **stand-in** rect for a special whose footprint the catalogue does not carry (ours): the
/// old constant, an 11x11 square for a monument and the cell plus its facing neighbour for a
/// bindstone. It is **not** the engine's rule ([`footprint_rect`] is: the bounding box of the
/// rotated solid mask) and the tests below pin it only as the fallback.
fn special_rect_estimate(kind: u16, x: u16, y: u16, angle: u16) -> [u16; 4] {
    if kind == 0x301 {
        // Eight facings, 45 degrees apart: east, south-east, south, ...
        let (dx, dy): (i32, i32) = match ((u32::from(angle) + 22) / 45) % 8 {
            0 => (1, 0),
            1 => (1, 1),
            2 => (0, 1),
            3 => (-1, 1),
            4 => (-1, 0),
            5 => (-1, -1),
            6 => (0, -1),
            _ => (1, -1),
        };
        let nx = u16::try_from(i32::from(x) + dx).unwrap_or(x);
        let ny = u16::try_from(i32::from(y) + dy).unwrap_or(y);
        [x, y, nx, ny]
    } else {
        [
            x.saturating_sub(5),
            y.saturating_sub(5),
            x.saturating_add(5),
            y.saturating_add(5),
        ]
    }
}

/// A building of the map's `0x0B` list.
#[derive(Clone, Copy, Debug)]
struct MapBuilding {
    x: u16,
    y: u16,
    angle: u16,
    kind: u8,
}

fn map_buildings(doc: &MapDocument) -> Vec<MapBuilding> {
    let Some(chunk) = doc.chunks_with(0x0B).into_iter().next() else {
        return Vec::new();
    };
    let stride = match chunk.version {
        3 => 11,
        2 => 10,
        1 => 9,
        _ => return Vec::new(),
    };
    chunk
        .payload
        .chunks_exact(stride)
        .filter_map(|r| {
            Some(MapBuilding {
                x: le16(r, 0)?,
                y: le16(r, 2)?,
                angle: le16(r, 4)?,
                kind: *r.get(8)?,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// the dump's chunks
// ---------------------------------------------------------------------------

fn chunk_map_path(i: &FreshInputs<'_>) -> ChunkOut {
    let mut w = Wr::default();
    w.wstr(&i.spec.map_path);
    ChunkOut::new(0x1C, 2, w.0)
}

/// `0x1A/s1`: the sector-in-use table, 65,535 words: 1 for every sector id up to the highest one
/// the grid holds (the engine's allocation counter, which its history can push higher).
fn chunk_sector_table(world: &World) -> ChunkOut {
    let top = world
        .grid
        .cells()
        .iter()
        .map(|c| usize::from(c.sector))
        .max()
        .unwrap_or(0);
    let mut w = Wr::default();
    for n in 0..65_535usize {
        w.u16(u16::from(n >= 1 && n <= top));
    }
    ChunkOut::slotted(0x1A, 1, 6, w.0)
}

/// Whether the engine tracks an object of this type for resource regrowth: the ranges
/// 0x80..0x200, 0x500..0x600 and 0x600..0x780 (the insert paths 0x6C0110, 0x6C0450 and 0x6C04E0,
/// the map loader 0x6BC980).
fn regrows(kind: u16) -> bool {
    (0x80..0x200).contains(&kind) || (0x500..0x780).contains(&kind)
}

/// The engine's regrowth period in steps (0x71E100 resets the counter to this).
const REGROWTH_PERIOD: u64 = 600;

/// The regrowth counter in the header of chunk `0x12`: it starts at 600 (0x71CF30), loses one per
/// step and is reloaded when it reaches 0 (0x6BE8C0). [trace T-001: 462 at step 1338]
fn regrowth_countdown(tick: u64) -> u16 {
    (REGROWTH_PERIOD - tick % REGROWTH_PERIOD) as u16
}

/// `0x13`: the regrowth accumulators, a map from object id to a 16-bit fraction (writer 0x71DB20,
/// updated by 0x6BE8C0). Every `REGROWTH_PERIOD` steps each tracked object adds
/// `(ResourceAmount << 16) / 100` to its fraction, the overflow going into its current amount; the
/// fraction after `k` periods is therefore `k * ((amount << 16) / 100)` modulo 65,536. Entries are
/// `{u16 id, u16 fraction}` in id order. [exact on the 120 entries of the start save at step 1338]
fn chunk_regrowth(p: &Placements, tick: u64) -> ChunkOut {
    let periods = tick / REGROWTH_PERIOD;
    let mut w = Wr::default();
    if let Some(fractions) = &p.fractions {
        for (id, f) in fractions {
            w.u16(*id).u16(*f);
        }
        return ChunkOut::new(0x13, 1, w.0);
    }
    let mut rows = p.regrowing.clone();
    rows.sort_unstable();
    for (id, amount) in rows {
        let step = u64::from(amount) << 16;
        let frac = (periods * (step / 100)) & 0xFFFF;
        w.u16(id).u16(frac as u16);
    }
    ChunkOut::new(0x13, 1, w.0)
}

/// The step count a special's slot timer starts from (map loader 0x6BC980, script path 0x6C01E0).
const SLOT_TIMER: u16 = 60;

/// `0x33`: one slot record per special object (writer 0x71DB20 via 0x755570, reader 0x71CFF0 via
/// 0x755190). The loader reads a `u16` count first and does not check the chunk's end, so the
/// chunk must never be empty: an empty one leaves the count uninitialised and the reader runs off
/// the stream (`bad_alloc` in the original, SAVE-01-T5).
///
/// Record: `{u16 object id, u16 owner 0, u8 capacity, u16 timer 60, u16 0, u16 0, u16 1, u16 1,
/// u16 effect 0, u16 0, 4 zero bytes, u16 0 (byte list), u16 0 (word list), u16 n, n x {u16 x,
/// u16 y, u8 side, u16 0}}`: the state the map loader gives a special when it places it. The
/// cells are the special's slots, the thinned ring around its footprint (0x6B8250, 0x6B8140).
fn chunk_special_slots(p: &Placements, catalog: Option<&FootprintCatalog>) -> ChunkOut {
    let mut w = Wr::default();
    w.u16(p.specials.len() as u16);
    for s in &p.specials {
        let cells = special_slot_cells(catalog, s);
        w.u16(s.id)
            .u16(0)
            .u8(s.capacity)
            .u16(SLOT_TIMER)
            .u16(0)
            .u16(0)
            .u16(1)
            .u16(1)
            .u16(0)
            .u16(0)
            .u32(0)
            .u16(0)
            .u16(0)
            .u16(cells.len() as u16);
        for (x, y, side) in cells {
            w.u16(x).u16(y).u8(side).u16(0);
        }
    }
    ChunkOut::new(0x33, 2, w.0)
}

/// A 61 x 61 flag grid over a footprint, index `i * 61 + j` for the cell `(i - 30, j - 30)`.
struct SlotGrid(Vec<bool>);

impl SlotGrid {
    const SIDE: usize = sf_game::footprint::MASK_SIDE;

    fn new() -> Self {
        SlotGrid(vec![false; Self::SIDE * Self::SIDE])
    }
    fn get(&self, i: usize, j: usize) -> bool {
        i < Self::SIDE && j < Self::SIDE && self.flat(i * Self::SIDE + j)
    }
    fn flat(&self, k: usize) -> bool {
        self.0.get(k).copied().unwrap_or(false)
    }
    fn set(&mut self, i: usize, j: usize, v: bool) {
        if i < Self::SIDE && j < Self::SIDE {
            if let Some(c) = self.0.get_mut(i * Self::SIDE + j) {
                *c = v;
            }
        }
    }
    /// Any of the four neighbours of `(i, j)` set.
    fn near(&self, i: usize, j: usize) -> bool {
        self.get(i + 1, j)
            || self.get(i, j + 1)
            || (i > 0 && self.get(i - 1, j))
            || (j > 0 && self.get(i, j - 1))
    }
}

/// The slot cells of a special object (ring 0x6B8250, list 0x6B8140). On the 61 x 61 footprint
/// grid a free cell next to a solid one (4-neighbourhood) is on the ring; the ring is thinned in
/// grid order (`dx` outer, `dy` inner), keeping a cell when none of its four neighbours was kept.
/// The list runs `dx` from +30 down to -29 (the grid's first row is never read) and `dy` upwards;
/// each cell's side says where the footprint is: 0 when the cell at `dx + 1` is solid, else 2 for
/// `dy - 1`, 4 for `dx - 1`, 6 for `dy + 1`, looked up in the flat grid as the engine does. A
/// type without an outline has no slots.
fn special_slot_cells(catalog: Option<&FootprintCatalog>, s: &SpecialSlot) -> Vec<(u16, u16, u8)> {
    const SIDE: usize = SlotGrid::SIDE;
    const HALF: i32 = (SIDE / 2) as i32;
    let Some(shape) = catalog.and_then(|c| c.objects.get(&s.kind)) else {
        return Vec::new();
    };
    let mut solid = SlotGrid::new();
    for (dx, dy, bits) in shape.mask(s.angle).cells() {
        if bits & mask_bits::SOLID != 0 {
            if let (Ok(i), Ok(j)) = (usize::try_from(dx + HALF), usize::try_from(dy + HALF)) {
                solid.set(i, j, true);
            }
        }
    }
    let mut ring = SlotGrid::new();
    for i in 0..SIDE {
        for j in 0..SIDE {
            ring.set(i, j, !solid.get(i, j) && solid.near(i, j));
        }
    }
    let mut kept = SlotGrid::new();
    for i in 0..SIDE {
        for j in 0..SIDE {
            let keep = ring.get(i, j) && !kept.near(i, j);
            kept.set(i, j, keep);
        }
    }
    let flat = |k: Option<usize>| k.is_some_and(|k| solid.flat(k));
    let offset = |base: u16, d: usize| {
        let d = i32::try_from(d).unwrap_or(0) - HALF;
        u16::try_from(i32::from(base) + d).unwrap_or(base)
    };
    let mut out = Vec::new();
    for i in (1..SIDE).rev() {
        for j in 0..SIDE {
            if !kept.get(i, j) {
                continue;
            }
            let k = i * SIDE + j;
            let side = if flat(k.checked_add(SIDE)) {
                0
            } else if flat(k.checked_sub(1)) {
                2
            } else if flat(k.checked_sub(SIDE)) {
                4
            } else if flat(k.checked_add(1)) {
                6
            } else {
                0
            };
            out.push((offset(s.x, i), offset(s.y, j), side));
        }
    }
    out
}

/// `0x12`: the object table. Header, as the engine writes it (T-001 levelup and main saves: the
/// allocator cursor, a word that stays at the map's 1,721 placements while rows come and go,
/// the live count; the start save's are equal — its ids are contiguous): the world's allocator
/// cursor, the map's placement count, the live count, the steps until the next resource
/// regrowth (see [`regrowth_countdown`]); then `{u16 id, 19-byte object}` per object.
fn chunk_objects(p: &Placements, cursor: u16, placed: u16, tick: u64) -> ChunkOut {
    let mut w = Wr::default();
    let top = p.objects.iter().map(|o| o.id).max().unwrap_or(0);
    let n = p.objects.len() as u16;
    w.u16(cursor.max(top))
        .u16(placed)
        .u16(n)
        .u16(regrowth_countdown(tick));
    for o in &p.objects {
        w.u16(o.id)
            .u16(o.kind)
            .u16(o.x)
            .u16(o.y)
            .u16(o.data_packet)
            .u16(o.angle)
            .u8(o.flags);
        for r in o.rect {
            w.u16(r);
        }
    }
    ChunkOut::new(0x12, 5, w.0)
}

/// `0x18`: the resource data. `u16 max_used`, then `{u16 id, 32-byte entry}`. `figures` holds
/// the packets the figure records name: the workers' chain progress and a corpse's meat left
/// ([`chunk_figures`]).
fn chunk_xdata(p: &Placements, figures: &BTreeMap<u16, [u8; 32]>) -> ChunkOut {
    let mut w = Wr::default();
    let top = p
        .xdata
        .keys()
        .chain(figures.keys())
        .copied()
        .max()
        .unwrap_or(0);
    w.u16(top);
    for (id, e) in p.xdata.iter().chain(figures.iter()) {
        w.u16(*id).bytes(e);
    }
    ChunkOut::new(0x18, 3, w.0)
}

/// `0x0A`: the buildings of the map. The engine's per-building work-place list (7-byte entries)
/// is left empty; type, race, life and workers come from the building table (chunk 2029).
fn chunk_buildings(i: &FreshInputs<'_>) -> ChunkOut {
    let list = map_buildings(i.doc);
    let table = i.database.and_then(|d| d.table(2029));
    let mut w = Wr::default();
    let n = list.len() as u16;
    w.u16(n).u16(n);
    for (k, b) in list.iter().enumerate() {
        let row = table.and_then(|t| {
            t.iter()
                .find(|r| r.u16("BuildingID").map(|id| id.to_le_bytes()[0]) == Some(b.kind))
        });
        let race = row.and_then(|r| r.u16("RaceID")).unwrap_or(0) as u8;
        let life = row.and_then(|r| r.u16("LifePoints")).unwrap_or(100);
        w.u16(k as u16 + 1)
            .u16(b.x)
            .u16(b.y)
            .u16(0)
            .u8(b.kind)
            .u8(race)
            .u8(3);
        w.u16(0)
            .u16(0)
            .u16(life)
            .u16(life)
            .u16(life)
            .u16(0)
            .u16(0)
            .u16(b.angle);
        w.u16(0); // no work-place entries
        w.zeros(8).u8(0).u8(0).u8(1);
        w.u16(0).u16(0);
    }
    ChunkOut::new(0x0A, 11, w.0)
}

/// `0x10`: the figures of the world, with the x-data keys its workers need (the packets the
/// caller must add to `0x18`, SAVE-01-T21) - starting at `first_key`, past the map's packets.
fn chunk_figures(
    i: &FreshInputs<'_>,
    first_key: u16,
) -> Result<(ChunkOut, BTreeMap<u16, [u8; 32]>), SaveGameError> {
    // The records start from the engine's creation values for what the world does not model
    // (SAVE-01-T6): scale, head, creo, actions, ability slots and the avatar's kind and clan.
    let defaults = EngineDefaults::from_database(i.database);
    let block = db_hero_block(i);
    let carry = Carry {
        max_used: 0,
        figures: defaults.records(i.world, i.spec.avatar, &block),
    };
    let mut stream = savegame::collect_figures(i.world, &carry);
    // `collect_figures` writes the modelled fields as the world has them; put the creation
    // values back where the world leaves zeros.
    for (handle, saved) in stream.records.iter_mut() {
        if let Some(mut f) = saved.figure() {
            defaults.apply_modelled(&mut f, Some(*handle) == i.spec.avatar);
            f.write_engine_record(&mut saved.image);
        }
    }
    // A figure the world made has no record in any source, so it had no x-data key: give it the
    // pool's next id and write its worker packet (the chain progress the job record does not
    // hold, F4-14). A corpse's meat left (`0x32`, RTS-01-19) needs a packet the same way.
    let added = crate::rtssave::assign_worker_keys(&mut stream, None, None, first_key, i.world);
    let mut packets = crate::rtssave::worker_packets(&added, i.world);
    let next_free = added
        .iter()
        .map(|(_, key)| key.saturating_add(1))
        .max()
        .unwrap_or(first_key);
    let meat = crate::rtssave::assign_corpse_keys(&mut stream, None, next_free, i.world);
    packets.extend(crate::rtssave::corpse_packets(&meat, i.world));
    let payload = stream
        .to_bytes()
        .map_err(|e| SaveGameError::Chunk(format!("figures: {e}")))?;
    Ok((ChunkOut::new(0x10, 27, payload), packets))
}

/// `0x09`: the clock and random stream (15 bytes).
fn chunk_clock(world: &World) -> Result<ChunkOut, SaveGameError> {
    let step = u32::try_from(world.tick)
        .map_err(|_| SaveGameError::Chunk(format!("tick {} does not fit u32", world.tick)))?;
    let mut payload = savegame::write_clock(&[0; 15], &world.rng, step)
        .map_err(|e| SaveGameError::Chunk(format!("clock: {e}")))?;
    savegame::write_clock_option(&mut payload, world.monument_bullets());
    Ok(ChunkOut::new(0x09, 3, payload))
}

/// `0x2B`: the weather scheduler (SAVE-01-T3): `{last roll step, next roll step, minimum
/// spacing, maximum spacing, roll byte}` - the world's own scheduler words (RENDER-03-19).
///
/// The engine saves the live scheduler object (the roll 0x6ACCF0 writes it), not a value derived
/// from the clock: a map that has just loaded has not rolled yet and holds the constructor's
/// `{0, 0, 600, 1800, 0}` (0x006ACE40), while a game that has run holds the step of its last
/// roll and the step of the next one, `tick + 300 + 600 + (1800 - 600) * residue / 100`, where
/// the residue is what the roulette left of the 0..100 draw. The last byte is the world's last
/// stage-9 draw (CORE-01-07). The slot is not saved; it is picked again at the next roll.
fn chunk_stamps(world: &World) -> ChunkOut {
    let scheduler = &world.weather;
    let mut w = Wr::default();
    w.u32(scheduler.last_roll_step)
        .u32(scheduler.next_roll_step)
        .u32(scheduler.min_spacing)
        .u32(scheduler.max_spacing);
    w.u8(world.weather_roll);
    ChunkOut::new(0x2B, 1, w.0)
}

/// `0x15`: the player table. One player: slot 1, the avatar's figure, the name and the id of the
/// start object (300 bytes of slot, SAVE-01-13).
fn chunk_players(i: &FreshInputs<'_>, start_object: u16) -> ChunkOut {
    // The record's name is a saved string, so the fields after it move with its length: the
    // record is built in the writer's field order (`rtssave::new_player_chunk`), not at fixed
    // offsets (SAVE-01-T11).
    ChunkOut::new(
        0x15,
        23,
        crate::rtssave::new_player_chunk_for(
            i.world,
            i.spec.avatar.unwrap_or(0),
            &i.spec.player,
            start_object,
        ),
    )
}

/// The cells a building's footprint covers, as the bounding box `(x0, y0, x1, y1)` of its mask
/// around the anchor.
fn building_box(catalog: Option<&FootprintCatalog>, b: &MapBuilding) -> (u16, u16, u16, u16) {
    let mut bounds = (0i32, 0i32, 0i32, 0i32);
    if let Some(shape) = catalog
        .and_then(|c| c.buildings.get(&b.kind))
        .filter(|s| s.valid)
    {
        for (dx, dy, bits) in shape.mask(b.angle).cells() {
            if bits & mask_bits::SOLID != 0 {
                bounds = (
                    bounds.0.min(dx),
                    bounds.1.min(dy),
                    bounds.2.max(dx),
                    bounds.3.max(dy),
                );
            }
        }
    }
    let abs = |base: u16, d: i32| u16::try_from(i32::from(base) + d).unwrap_or(base);
    (
        abs(b.x, bounds.0),
        abs(b.y, bounds.1),
        abs(b.x, bounds.2),
        abs(b.y, bounds.3),
    )
}

/// `0x08`: the tile lists. For each of the 128 x 128 sectors of 8 x 8 cells (index
/// `(x >> 3) * 128 + (y >> 3)`), four counted `u16` lists: the figures standing in it, the
/// buildings and objects whose footprint touches it (their anchor's sector when they have none),
/// and the start-point and work-area objects, numbered from 1.
fn chunk_tile_lists(
    world: &World,
    objects: &[ObjectRow],
    buildings: &[MapBuilding],
    catalog: Option<&FootprintCatalog>,
) -> ChunkOut {
    const SIDE: usize = 128;
    let sector = |x: u16, y: u16| (usize::from(x >> 3)) * SIDE + usize::from(y >> 3);
    let span = |x0: u16, y0: u16, x1: u16, y1: u16| -> Vec<usize> {
        let mut v = Vec::new();
        for sx in (x0 >> 3)..=(x1 >> 3) {
            for sy in (y0 >> 3)..=(y1 >> 3) {
                v.push(usize::from(sx) * SIDE + usize::from(sy));
            }
        }
        v
    };
    let mut figures: BTreeMap<usize, Vec<u16>> = BTreeMap::new();
    for (idx, f) in world.figures() {
        if f.is_free() {
            continue;
        }
        figures
            .entry(sector(f.cell.x, f.cell.y))
            .or_default()
            .push(idx);
    }
    let mut blds: BTreeMap<usize, Vec<u16>> = BTreeMap::new();
    for (k, b) in buildings.iter().enumerate() {
        let (x0, y0, x1, y1) = building_box(catalog, b);
        for s in span(x0, y0, x1, y1) {
            blds.entry(s).or_default().push(k as u16 + 1);
        }
    }
    let mut objs: BTreeMap<usize, Vec<u16>> = BTreeMap::new();
    let mut areas: BTreeMap<usize, Vec<u16>> = BTreeMap::new();
    let mut numbered: Vec<&ObjectRow> = objects
        .iter()
        .filter(|o| o.kind == 0x301)
        .take(1)
        .chain(objects.iter().filter(|o| o.kind == 0x842))
        .collect();
    numbered.sort_by_key(|o| o.kind != 0x301);
    for (no, o) in (1u16..).zip(numbered) {
        areas.entry(sector(o.x, o.y)).or_default().push(no);
    }
    for o in objects {
        let sectors = if o.rect == [0; 4] {
            vec![sector(o.x, o.y)]
        } else {
            span(
                o.rect[0].min(o.x),
                o.rect[1].min(o.y),
                o.rect[2].max(o.x),
                o.rect[3].max(o.y),
            )
        };
        for s in sectors {
            objs.entry(s).or_default().push(o.id);
        }
    }
    let mut w = Wr::default();
    for s in 0..SIDE * SIDE {
        for list in [figures.get(&s), blds.get(&s), objs.get(&s), areas.get(&s)] {
            let l = list.map_or(&[][..], Vec::as_slice);
            w.u16(l.len() as u16);
            for v in l {
                w.u16(*v);
            }
        }
    }
    ChunkOut::new(0x08, 2, w.0)
}

/// `0x34`: the coarse node graph (the region tree), from the grid.
fn chunk_region_tree(world: &World) -> ChunkOut {
    let tree = QuadTree::build(&world.grid);
    let mut w = Wr::default();
    w.u32(0); // no pairs
    w.u32(tree.nodes().len() as u32);
    for n in tree.nodes() {
        w.u32(n.parent).u16(n.size).u16(n.x).u16(n.y).u16(n.sector);
        for c in n.children {
            w.u32(c);
        }
        w.u32(n.adjacent.len() as u32);
        for a in &n.adjacent {
            w.u32(*a);
        }
    }
    ChunkOut::new(0x34, 1, w.0)
}

/// `0x39`: per-figure lists (0x6CAFB6). `u16 max_used`, `u32 count`, then per figure
/// `{u16 handle, u16 n, n x u16, u16 m, m x u16}`; a figure that has met nobody has both lists empty.
fn chunk_figure_lists(world: &World) -> ChunkOut {
    let live: Vec<u16> = world
        .figures()
        .filter(|(_, f)| !f.is_free())
        .map(|(i, _)| i)
        .collect();
    let top = live.iter().copied().max().unwrap_or(0);
    let mut w = Wr::default();
    w.u16(top).u32(live.len() as u32);
    for h in live {
        w.u16(h).u16(0).u16(0);
    }
    ChunkOut::new(0x39, 1, w.0)
}

/// `0x816`: the database client's three command streams (writer `0x00661370`, one record per
/// stream from `0x007A2190`: `u32 capacity`, the capacity's bytes, then three `u32`: end of
/// data, write position, a counter). The capacities are the client constructor's
/// (`0x00661110`: 65,536 / 262,144 / 262,144) and do not depend on the map; a load replaces
/// them with the file's own words. A game at step 0 has recorded no command, so the streams are
/// empty with those capacities. The retail Greyfell save's own buffers (its recorded `dI`
/// packets) are carried when a save is loaded; a fresh game has none.
fn chunk_world_tables(_world: &World) -> ChunkOut {
    ChunkOut::new(
        sf_save::commandstreams::COMMAND_STREAMS_CHUNK_ID,
        sf_save::commandstreams::COMMAND_STREAMS_VERSION,
        sf_save::commandstreams::CommandStreams::start().encode(),
    )
}

/// `0xFA2`: the fog overlay, all unexplored; the fourth list names the start object (the engine
/// reveals around it).
fn chunk_fog(world: &World, start_object: u16) -> ChunkOut {
    let step = world.tick as u32;
    let header = GdUnexploredHeader {
        byte_04: 0,
        words: [step, step, 18, 0],
        byte_18: 150,
        half_1a: 1,
        half_1c: 1,
        word_20: 0,
        word_00: 1,
        lists: [Vec::new(), Vec::new(), Vec::new(), vec![start_object]],
        triples: Vec::new(),
    };
    let mut payload = header.encode();
    payload.resize(payload.len() + 4 * 1024 * 1024, 0);
    ChunkOut::new(0xFA2, 6, payload)
}

/// The two words of the game-start data the pre-load screen writes (`0x00576760`, SAVE-01-16):
/// the premade-hero flag (`GameInfo+0x21C`) and the kit index (`+0x220`, UI-01-305).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GameKit {
    pub premade: bool,
    pub kit: u8,
}

/// `0x1B58`: the game-start data: the starter kit's file name and the hero block (SAVE-01-16).
fn chunk_game_info(i: &FreshInputs<'_>) -> ChunkOut {
    game_info_chunk(&i.spec.player, GameKit::default())
}

/// [`chunk_game_info`] with the session's kit words: a caller passes it among
/// [`Overrides::dump`].
pub fn game_info_chunk(player: &str, kit: GameKit) -> ChunkOut {
    let mut w = Wr::default();
    w.u32(0);
    w.wstr("figure_template\\starterkit\\SK_0701.des");
    w.u32(u32::from(kit.premade));
    w.bytes(&[kit.kit]);
    w.bytes(&hex("0000 01000000 00000000 00"));
    w.bytes(&starter_hero_block(player, None));
    // The carried item list: none.
    w.u32(0);
    ChunkOut::new(0x1B58, 8, w.0)
}

/// The kit words of a `0x1B58` payload: after `u32` and the template path's `wstr` (a `u32`
/// count of UTF-16 units, then the units). `None` for a payload cut short.
pub fn read_game_kit(payload: &[u8]) -> Option<GameKit> {
    let word = |at: usize| {
        let bytes = payload.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let units = usize::try_from(word(4)?).ok()?;
    let at = units.checked_mul(2)?.checked_add(8)?;
    Some(GameKit {
        premade: word(at)? != 0,
        kit: *payload.get(at.checked_add(4)?)?,
    })
}

/// The dump's chunks in the order the engine writes them (SAVE-01-08).
pub fn dump_chunks(i: &FreshInputs<'_>) -> Result<Vec<ChunkOut>, SaveGameError> {
    let catalog = i.database.map(FootprintCatalog::from_database);
    let mut placements = place_objects(i.doc, i.database, catalog.as_ref());
    let placed = placements.objects.len() as u16;
    let trees = carry_world_deposits(&mut placements, i.world);
    // The world's object table over the map's rows (SAVE-01-T3): what the scripts made of them.
    carry_world_objects(&mut placements, i.world, i.database, catalog.as_ref());
    let cursor = i
        .world
        .map_objects
        .last_id()
        .max(i.world.rts.objects.last_id);
    let buildings = map_buildings(i.doc);
    // The figures' chunk and the x-data packets it needs beside the map's own (SAVE-01-T21: the
    // workers' chain progress and a corpse's meat left).
    let (figures_chunk, figure_packets) = chunk_figures(
        i,
        placements
            .xdata
            .keys()
            .copied()
            .max()
            .unwrap_or(0)
            .saturating_add(1),
    )?;
    let empty = |id: u16, version: u16| ChunkOut::new(id, version, Vec::new());
    let mut t = vec![
        chunk_map_path(i),
        ChunkOut::slotted(0x1A, 0, 6, savegame::write_cells(&i.world.grid)),
        chunk_sector_table(i.world),
        chunk_objects(&placements, cursor, placed, i.world.tick),
        ChunkOut::new(0x21, 2, vec![0, 0]),
        chunk_regrowth(&placements, i.world.tick),
        ChunkOut::new(0x1B, 1, trees),
        // The object manager's field list (0x29 v1, writer 0x0071DB20): the sown fields' ids in
        // sowing order, no header (RTS-01-23). The engine creates the chunk even when the vector
        // is empty, so a new game's save carries the empty chunk the retail start save has.
        ChunkOut::new(0x29, 1, crate::rtssave::write_fields(i.world)),
        chunk_special_slots(&placements, catalog.as_ref()),
        chunk_buildings(i),
        empty(0x30, 1),
        empty(0x32, 3),
        figures_chunk,
        // The delayed-event queue (0x006E0120's vector, chunk `0x27` v1): the live world's
        // records, as the engine's save writer writes them (loader 0x006EF990); an empty
        // queue writes the empty chunk a new game's save carries.
        ChunkOut::new(0x27, 1, savegame::write_delayed(i.world)),
        empty(0x2D, 1),
        empty(0x36, 1),
        chunk_clock(i.world)?,
        ChunkOut::new(0x0D, 2, hex(CHUNK_0D)),
        ChunkOut::new(0x0F, 2, vec![0, 0]),
        chunk_players(i, placements.start_object),
        empty(0x26, 1),
        ChunkOut::new(0x17, 7, vec![0, 0]),
        ChunkOut::new(0x3D, 1, vec![0; 4]),
        chunk_tile_lists(i.world, &placements.objects, &buildings, catalog.as_ref()),
        chunk_xdata(&placements, &figure_packets),
        chunk_stamps(i.world),
        // The strategy AI (SAVE-01-T7).
        ChunkOut::new(0x31, 3, i.world.ai_save_payload()),
        chunk_region_tree(i.world),
        chunk_figure_lists(i.world),
        if i.world.player_stats.iter().next().is_some() {
            // A world with counters writes them (UI-01-91c). Our start creates the player's record
            // with the engine's lobby team (`World::start_player_stats`: the avatar placement
            // 0x006BA730 writes the global id, 100 for the human), so the world's own record is
            // written; a world built without a start (a fixture) writes what it holds.
            ChunkOut::new(0x05, 3, crate::statssave::write(&i.world.player_stats))
        } else {
            // No record: an empty table. A game's start always creates the record (the engine's
            // placement, SAVE-01-T27), so this is a world that never had a player of its own; a
            // record inserted here would appear in the loaded world and nowhere in this one.
            ChunkOut::new(0x05, 3, 0u16.to_le_bytes().to_vec())
        },
        chunk_world_tables(i.world),
        // The script state machines: an empty table until a script module supplies one.
        ChunkOut::new(0x1770, 13, vec![0; 4]),
        chunk_game_info(i),
        ChunkOut::new(0xFA0, 1, hex(CHUNK_FA0)),
        ChunkOut::new(camera::CHUNK, camera::VERSION, hex(CHUNK_FA1)),
        chunk_fog(i.world, placements.start_object),
        ChunkOut::new(0x1388, 2, vec![0; 4]),
    ];
    for slot in 1..=7 {
        t.push(ChunkOut::slotted(0x1389, slot, 1, vec![0; 4]));
    }
    t.push(ChunkOut::new(0x138C, 1, vec![0; 4]));
    // The formation table (chunk 0x0E, 0x007106CD): between the effects and the players. The
    // engine writes no chunk when the container is empty, so a world without a formation keeps
    // the chunk set the start save has.
    let formations = sf_game::savegame::FormationTable::of(i.world);
    if !formations.is_empty() {
        let at = t.iter().position(|c| c.id == 0x15).unwrap_or(t.len());
        t.insert(
            at,
            ChunkOut::new(
                crate::CHUNK_FORMATIONS,
                crate::FORMATION_CHUNK_VERSION,
                formations
                    .encode(crate::FORMATION_CHUNK_VERSION)
                    .map_err(|e| SaveGameError::Chunk(format!("formations: {e}")))?,
            ),
        );
    }
    rts_overlay(&mut t, i.world)?;
    Ok(overlay(t, &[]))
}

/// The RTS state of the world over the map's (RTS-01-14): the buildings the players placed, the
/// goods and rune power, the monument owners. A world without RTS state keeps the map's chunks.
fn rts_overlay(t: &mut [ChunkOut], world: &sf_game::World) -> Result<(), SaveGameError> {
    for c in t.iter_mut() {
        match c.id {
            // The world's building table is the state, of every owner (SAVE-01-T10): the engine's
            // writer 0x006C7F10 walks its live records, and a fallen building's record is freed
            // by the teardown 0x006DAA30, so a hut the player burnt is not in the save. Laying
            // only the players' records over the map's list wrote every burnt NPC hut back
            // standing at the map's life (the owner's 11-18 row: the destroyed houses returned).
            // The map's header word stays the floor of the highest index ever used.
            // An empty live table is no building at all, not the map's list (REVISIT-003).
            0x0A if crate::platform::rts_records_live(world) => {
                let map_max = crate::rtssave::read_buildings(&c.payload)
                    .map(|(max_used, _)| max_used)
                    .unwrap_or(0);
                c.payload = crate::rtssave::write_buildings(map_max, &world.rts.records);
            }
            0x15 => {
                c.payload = crate::rtssave::patch_players(&c.payload, world)?;
            }
            // The production queues (0x21 v2): what the monuments are producing. The figure each entry
            // reserved is in the figures chunk, so an empty map here left it inside for good.
            0x21 => c.payload = crate::rtssave::write_queues(world),
            0x33 => {
                c.payload = crate::rtssave::patch_slots(&c.payload, world)?;
            }
            crate::upgradesave::CHUNK_COUNTDOWNS if !world.rts.upgrading.is_empty() => {
                c.payload = crate::upgradesave::write_countdowns(&world.rts.upgrading);
            }
            _ => {}
        }
    }
    Ok(())
}

/// The campaign's number for the Greyfell map in the player database (the first word of the bind
/// point and marker records), used when neither the world nor the map path names a platform.
const CAMPAIGN_MAP_ID: u32 = 63;

/// The platform number the save is written for (CAMPAIGN-01-03): the running world's when it
/// knows one, else the `GameData.cff` row the map path names, else Greyfell's.
fn campaign_map_id(i: &FreshInputs<'_>) -> u32 {
    if i.world.platform != 0 {
        return i.world.platform;
    }
    i.database
        .and_then(|db| sf_game::CampaignTables::from_database(db).platform_of_map(&i.spec.map_path))
        .filter(|id| *id != 0)
        .unwrap_or(CAMPAIGN_MAP_ID)
}

/// `DB 0x7F9` and `0x7FA`: the merchants and their goods (writer 0x651CC0). The engine loads both
/// from `GameData.cff` (tables 2041 `merchants`, 4-byte rows, and 2042 `merchant_items`, 6-byte
/// rows) and writes the table back: `0x7FA` is the table 2042 payload unchanged and `0x7F9` the
/// sorted set of every id the first table names, as `u32`. [exact against the start save]
fn merchant_chunks(db: Option<&Database>, world: &World) -> (Vec<u8>, Vec<u8>) {
    let Some(db) = db else {
        return (Vec::new(), Vec::new());
    };
    let mut ids = std::collections::BTreeSet::new();
    if let Some(t) = db.table(2041) {
        for row in t.records.iter().map(|r| r.bytes()) {
            for at in (0..row.len().saturating_sub(1)).step_by(2) {
                if let Some(v) = le16(row, at) {
                    ids.insert(u32::from(v));
                }
            }
        }
    }
    let mut merchants = Wr::default();
    for id in ids {
        merchants.u32(id);
    }
    // The goods are the table's own until a trade changes them (ITEM-01-4).
    let goods = if world.trade.catalog.is_some() && !world.trade.is_pristine() {
        lootsave::encode_goods(world.trade.all_goods())
    } else {
        db.table(2042).map(|t| t.raw_payload()).unwrap_or_default()
    };
    (merchants.0, goods)
}

/// `DB 0x80C`: the loot store (writer 0x652370, SAVE-01-T4): an entry per chest of the map
/// (objects with the table flag `0x80`, object flag 4) with the items the world's chest holds (a
/// new world rolls every chest when its map is built, so each has its contents), and the corpses
/// of the world that hold loot. Missing from this file used to be *every* chest's contents: the
/// drop table decides which objects are chests in the app (`looting::chests_in`, the loot
/// catalog's `object_slots`), and the map's rows of Coop_08_light carry no `0x80`, so the
/// flag-derived list was empty while the world held 61 chests.
/// The platform number the *loot store's* entries are keyed with: the world's own platform, the
/// free game's `0x1A0A` = 6666 when the session is a free game (`FREE_GAME_PLATFORM`: the engine's
/// fallback for a map table 2052 does not list, 0x0066CE80), else the campaign map's number. The
/// loader keys the store by the platform its saved state machines carry (`lootsave::platform_of`),
/// so a free game's chests were written under 63 and read under 6666 - none matched.
fn store_map_id(i: &FreshInputs<'_>) -> u32 {
    // The engine's fallback platform for a map table 2052 does not list is `0x1A0A` = 6666
    // (0x0066CE80, FREEGAME-01-02).
    if i.world.platform != 0 {
        return i.world.platform;
    }
    if i.world.is_free_game() {
        return sf_game::ai::FREE_GAME_PLATFORM;
    }
    campaign_map_id(i)
}

fn chunk_markers(i: &FreshInputs<'_>) -> Vec<u8> {
    use lootsave::KIND_OBJECT;
    let placements = place_objects(i.doc, i.database, None);
    let map_id = store_map_id(i);
    let mut chests: std::collections::BTreeMap<u16, Vec<u16>> = placements
        .objects
        .iter()
        .filter(|o| o.flags & 4 != 0)
        .map(|o| {
            (
                o.id,
                i.world
                    .loot
                    .chest_items(o.id)
                    .map(<[u16]>::to_vec)
                    .unwrap_or_default(),
            )
        })
        .collect();
    // The world's own chests, by the handle the app opens them with (`placed_object_handles`):
    // their contents are the state a save carries, whichever rule made them a chest.
    for (chest, items) in i.world.loot.chests() {
        chests.insert(chest, items.to_vec());
    }
    let mut entries: Vec<lootsave::StoreEntry> = chests
        .into_iter()
        .map(|(id, items)| lootsave::StoreEntry::new(map_id, KIND_OBJECT, id, &items))
        .collect();
    entries.extend(lootsave::corpse_entries(i.world, map_id));
    entries.sort_by_key(|e| (e.map, e.kind, e.target));
    lootsave::encode_store(&entries)
}

/// The starter kit's items by database page (slot, item, count), with whatever the world's hero
/// has taken since, placed by [`lootsave::place_items`].
fn kit_pages(i: &FreshInputs<'_>) -> std::collections::BTreeMap<u8, Vec<(u16, u16, u16)>> {
    let mut kit = std::collections::BTreeMap::new();
    // The Greyfell start save's spell book, unless the world's hero holds a book of its own
    // (the kit of its school, SPELL-01-25).
    let world_book = i
        .world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .is_some_and(|inv| inv.entries.iter().any(|e| e.page == 0x09));
    if !world_book {
        kit.insert(0x09u8, vec![(0u16, 1578u16, 1u16)]);
    }
    kit.insert(0x20, vec![(0, 1270, 1), (1, 1272, 1)]);
    kit.insert(
        0x1A,
        [280u16, 264, 276, 272, 167, 262, 270]
            .iter()
            .enumerate()
            .map(|(n, item)| (n as u16, *item, 1))
            .collect(),
    );
    let table = i.database.and_then(|d| d.table(2003));
    let page_of = |item: u16| -> u8 {
        if let Some(info) = i.world.loot.catalog.as_ref().and_then(|c| c.item(item)) {
            return info.page();
        }
        table
            .and_then(|t| {
                t.iter().find(|r| r.u16("ItemID") == Some(item)).map(|r| {
                    lootsave::page_of_types(
                        r.u8("ItemType1").unwrap_or(0),
                        r.u8("ItemType2").unwrap_or(0),
                    )
                })
            })
            .unwrap_or(0)
    };
    let inventory = i
        .world
        .loot
        .inventories()
        .find(|(o, _)| *o == sf_game::avatar::HERO_OWNER)
        .map(|(_, inv)| inv);
    // The starter kit stands only for a hero the world holds no inventory of: a hero that has one
    // keeps exactly what it has, so a dropped or sold kit item does not come back and a spell scroll
    // the hero never had does not appear (SAVE-01-T14, playtest pt-grey F1).
    if inventory.is_some_and(|inv| !inv.entries.is_empty()) {
        kit.clear();
    }
    lootsave::place_items(&kit, inventory, &page_of)
}

/// The live hero block of the player database (`DB 0x7D0`): the starter hero with the purse the
/// world's hero holds, the avatar's cell as the current position (`+0x55`) and the active bind
/// point (`+0x5D`), which a new game sets to the map's first start point. The T-001 start save holds the avatar's cell
/// (69,265) in the first triplet and the start point (62,249) in the second.
fn db_hero_block(i: &FreshInputs<'_>) -> Vec<u8> {
    // The start position the engine writes into the block's second triplet (`+0x5D`): the
    // initial bind point / map start the player's death returns to (0x005A1A40, CAMPAIGN-01-B3).
    // The world's own (`play::build_world`, or a free game's chosen seat) wins over the map's
    // chunk-`0x37` first start point: the two are the same stones on Greyfell and Liannon but not
    // on Mirraw Thur, and a load reads this triplet back (`sf_gamesave::load`).
    let start = i
        .world
        .map_start
        .map(|c| (c.x, c.y))
        .or_else(|| i.doc.views.start_points.first().map(|p| (p.w0, p.w1)))
        .unwrap_or((0, 0));
    let mut hero = starter_hero_block(&i.spec.player, Some(start));
    // Once the player has an active bind point, that is what the triplet holds (0x00650710,
    // CAMPAIGN-01-13), with the number of the map it lies on.
    if let Some(point) = i.world.active_bind_point() {
        lootsave::apply_active_bind(&mut hero, point);
    }
    // The avatar-type word (`+0xD2`, SAVE-01-63/-81): 3/4/7 for the campaign slots, 7 for an
    // imported hero, the starter's 3 in a free game; the 0x817 page is keyed by it.
    if let Some(dst) =
        hero.get_mut(lootsave::AVATAR_TYPE_OFFSET..lootsave::AVATAR_TYPE_OFFSET.saturating_add(2))
    {
        dst.copy_from_slice(&i.world.avatar_type.to_le_bytes());
    }
    // The avatar's head (`+0x9F`): the word the creation screen chose or the loaded save holds,
    // carried into the figure record's head (`+180`) by `figrecord` (SAVE-01-17).
    if i.world.avatar_head != 0 {
        if let Some(dst) = hero.get_mut(HERO_HEAD..HERO_HEAD + 2) {
            dst.copy_from_slice(&i.world.avatar_head.to_le_bytes());
        }
    }
    if let Some(f) = i.spec.avatar.and_then(|h| i.world.figure(h)) {
        let mut xy = [0u8; 4];
        xy[..2].copy_from_slice(&f.cell.x.to_le_bytes());
        xy[2..].copy_from_slice(&f.cell.y.to_le_bytes());
        if let Some(dst) = hero.get_mut(HERO_POSITION + 4..HERO_POSITION + 8) {
            dst.copy_from_slice(&xy);
        }
    }
    let copper = i
        .world
        .loot
        .purses()
        .find(|(o, _)| *o == sf_game::avatar::HERO_OWNER)
        .map_or(0, |(_, c)| c);
    lootsave::apply_purse(&mut hero, 0, copper);
    // The hero's level, experience, points and abilities as the world holds them.
    if let Some(progress) = i.world.xp.hero(sf_game::avatar::HERO_OWNER) {
        lootsave::apply_progress(&mut hero, progress);
    }
    if let Some(slots) = i.world.xp.abilities(sf_game::avatar::HERO_OWNER) {
        for (n, slot) in slots.iter().take(10).enumerate() {
            let at = lootsave::ABILITY_SLOTS + 3 * n;
            if let Some(dst) = hero.get_mut(at..at + 3) {
                dst.copy_from_slice(slot);
            }
        }
    }
    hero
}

/// The hero block's current-position triplet `{u32 map, u16 x, u16 y}`.
/// The hero block's head word (`+0x9F`, SAVE-01-17): the figure record's head comes from it.
const HERO_HEAD: usize = 0x9F;
const HERO_POSITION: usize = 0x55;

/// The player database's chunks (SAVE-01-15): the starter hero, its kit and the campaign's
/// initial quest and bind-point tables.
pub fn db_chunks(i: &FreshInputs<'_>) -> Vec<ChunkOut> {
    let start = i.doc.views.start_points.first().map(|p| (p.w0, p.w1));
    let empty = |id: u16, slot: u16, version: u16| ChunkOut::slotted(id, slot, version, Vec::new());
    let hero = db_hero_block(i);
    // Whether the save is a campaign map's (its platform is table 2052's number for the path, and
    // the map has the campaign's start points; a free game has none). The player's campaign bind
    // point is a campaign rule only.
    let campaign_map = start.is_some()
        && (i.world.platform != 0
            || i.database
                .and_then(|db| {
                    sf_game::CampaignTables::from_database(db).platform_of_map(&i.spec.map_path)
                })
                .is_some_and(|id| id != 0));
    // The kit and the hero's own tables are the *player's hero*, so they are written only when the
    // save holds an avatar (`spec.avatar`, the avatar figure the dump leaves to the database). A
    // save without one (a test world, a map with no player) invents no inventory, memory or rune
    // board: a load then found state the world never had (SAVE-01-T16).
    let has_hero = i.spec.avatar.is_some();
    let pages = if has_hero {
        kit_pages(i)
    } else {
        std::collections::BTreeMap::new()
    };
    let page = |page: u8| -> Vec<u8> {
        let rows: Vec<lootsave::PageRow> = pages
            .get(&page)
            .map(|r| {
                r.iter()
                    .map(|(slot, item, count)| lootsave::PageRow {
                        player: 100,
                        slot: *slot,
                        item: *item,
                        count: *count,
                        tail: 0,
                    })
                    .collect()
            })
            .unwrap_or_default();
        lootsave::encode_rows(&rows)
    };
    // The player index by the block's last word (SAVE-01-63).
    let index = crate::dbpages::hero_index_page(&hero).unwrap_or_default();
    let mut t = vec![
        ChunkOut::new(0x7D0, 6, hero),
        ChunkOut::new(
            crate::dbpages::INDEX_CHUNK,
            crate::dbpages::INDEX_VERSION,
            index,
        ),
        {
            // `DB 0x815` v4: the player's bind points in acquisition order (CAMPAIGN-01-13); a
            // campaign world that has not bound anything starts with the map's first start point
            // (CAMPAIGN-01-04). A free game has no campaign bind point (no platform), so it
            // writes none and a load invents none (SAVE-01-T16).
            let points = if !i.world.bind_points.is_empty() {
                i.world.bind_points.clone()
            } else if campaign_map {
                vec![sf_game::BindPoint::at(
                    campaign_map_id(i),
                    sf_game::Cell::new(start.unwrap_or((0, 0)).0, start.unwrap_or((0, 0)).1),
                )]
            } else {
                Vec::new()
            };
            ChunkOut::new(0x815, 4, crate::herosave::encode_bind_points(&points))
        },
        ChunkOut::new(
            0x7E4,
            3,
            crate::herosave::encode_records(&crate::herosave::record_rows(i.world)),
        ),
        ChunkOut::new(0x7D7, 2, page(0x01)),
        ChunkOut::new(0x7D8, 2, page(0x08)),
        ChunkOut::new(0x7D9, 2, page(0x09)),
        empty(0x7E5, 0, 2),
    ];
    let mut kit = Vec::new();
    if has_hero {
        // The worn set is the avatar figure's own (the engine's hero block carries the same 16
        // ids): a character sheet the world holds wins, else the figure's equipment, else the
        // retail starter kit (SAVE-01-T18).
        let from_figure = i
            .spec
            .avatar
            .and_then(|h| i.world.figure(h))
            .map(|f| f.equipment);
        let from_world = i
            .world
            .heroes
            .equipment
            .get(&(sf_game::avatar::HERO_OWNER, 0))
            .copied();
        match (from_world, from_figure) {
            (Some(worn), _) if worn.iter().any(|v| *v != 0) => {
                for (slot, item) in worn.iter().enumerate().filter(|(_, v)| **v != 0) {
                    kit.extend(item_row(u16::try_from(slot).unwrap_or(0), *item));
                }
            }
            (_, Some(worn)) if worn.iter().any(|v| *v != 0) => {
                for (slot, item) in worn.iter().enumerate().filter(|(_, v)| **v != 0) {
                    kit.extend(item_row(u16::try_from(slot).unwrap_or(0), *item));
                }
            }
            _ => {
                for (slot, item) in KIT_EQUIPMENT {
                    kit.extend(item_row(slot, item));
                }
            }
        }
    }
    t.push(ChunkOut::slotted(0x7DA, 0, 2, kit));
    for s in 1..=5 {
        t.push(empty(0x7DA, s, 2));
    }
    // The spell memory (SPELL-01-25): the world's, else the Greyfell start save's one spell.
    for character in 0..crate::herosave::CHARACTERS {
        let key = u8::try_from(character).unwrap_or(0);
        let memory = i
            .world
            .heroes
            .memory
            .get(&(sf_game::avatar::HERO_OWNER, key))
            .copied();
        let rows = match (memory, character) {
            (Some(m), _) => lootsave::encode_rows(&crate::herosave::memory_rows(&m)),
            (None, 0) if has_hero => item_row(0, 1578),
            (None, _) => Vec::new(),
        };
        t.push(ChunkOut::slotted(0x7DB, character, 2, rows));
    }
    // The rune board (HERO-01-10): the world's, else the campaign start's human worker rune
    // (board item 796 on page 0x12, the Greyfell start save).
    let board = i
        .world
        .heroes
        .boards
        .get(&sf_game::avatar::HERO_OWNER)
        .copied();
    let board_rows = board.map(|b| crate::herosave::board_rows(&b));
    for s in 0..=7u16 {
        let payload = match (s, &board_rows) {
            (0, _) => page(0x10),
            (_, Some(rows)) => rows
                .iter()
                .find(|(slot, _)| *slot == s)
                .map(|(_, r)| lootsave::encode_rows(r))
                .unwrap_or_default(),
            (2, None) if has_hero => item_row(0, 796),
            _ => Vec::new(),
        };
        t.push(ChunkOut::slotted(0x7E3, s, 2, payload));
    }
    t.push(ChunkOut::new(0x7F1, 2, page(0x19)));
    for s in 1..=6u16 {
        let page_no = lootsave::PAGES
            .iter()
            .find(|t| t.chunk == 0x7F2 && t.slot == s)
            .map_or(0, |t| t.page);
        t.push(ChunkOut::slotted(0x7F2, s, 2, page(page_no)));
    }
    for s in 1..=6u16 {
        let page_no = lootsave::PAGES
            .iter()
            .find(|t| t.chunk == 0x7F3 && t.slot == s)
            .map_or(0, |t| t.page);
        t.push(ChunkOut::slotted(0x7F3, s, 2, page(page_no)));
    }
    // The script variables: `u32 0` until a script module supplies them.
    t.push(ChunkOut::new(0x7F5, 3, vec![0; 4]));
    t.push(ChunkOut::new(0x7FB, 2, page(0x26)));
    let (merchants, goods) = merchant_chunks(i.database, i.world);
    t.push(ChunkOut::new(0x7F9, 2, merchants));
    t.push(ChunkOut::new(0x7FA, 1, goods));
    // The kill counters behind the experience falloff (player 100 is the human).
    let kills: Vec<(u32, u16, u32)> = i
        .world
        .xp
        .kill_counts(sf_game::avatar::HERO_OWNER)
        .map(|(unit, count)| (100, unit, count))
        .collect();
    t.push(ChunkOut::new(0x7FD, 2, lootsave::encode_kills(&kills)));
    // The player database's two data pages: the goods table (empty; no retail sample carries a
    // row) and the fifteen-byte page's start row (`{100, 0, 0} -> {0, 0}`, the retail start
    // save's single row). Both come from the model, not from a literal (DATA-01-09).
    let pages = crate::dbpages::DbPages::start();
    t.push(ChunkOut::new(
        crate::dbpages::GOODS_CHUNK,
        crate::dbpages::GOODS_VERSION,
        crate::dbpages::encode_goods(&pages.goods),
    ));
    t.push(ChunkOut::new(0x80C, 1, chunk_markers(i)));
    t.push(empty(0x812, 0, 2));
    t.push(ChunkOut::new(
        crate::dbpages::CHECK_CHUNK,
        crate::dbpages::CHECK_VERSION,
        crate::dbpages::encode_check(&pages.check),
    ));
    {
        let mut w = Wr::default();
        w.bytes(&hex("0000 2041 cdcccc3d"));
        w.zeros(16);
        w.u32(i.world.tick as u32);
        t.push(ChunkOut::new(0xBB8, 2, w.0));
    }
    t
}

/// `0x2F`: the save-info chunk, with the screenshot when the caller has one.
fn save_info(i: &FreshInputs<'_>, frame: Option<&[u8]>) -> Vec<u8> {
    let avatar = i.spec.avatar.and_then(|h| i.world.figure(h));
    let level = avatar.map_or(1, |f| f.level.max(1));
    let mut w = Wr::default();
    w.u8(level);
    w.wstr(&i.spec.short_map_path());
    w.wstr(&i.spec.label);
    w.u32(i.spec.timestamp);
    w.u8(0).u8(0).u16(1);
    let mut equip = [0u16; 16];
    for (slot, item) in KIT_EQUIPMENT {
        if let Some(e) = equip.get_mut(usize::from(slot)) {
            *e = item;
        }
    }
    for e in equip {
        w.u16(e);
    }
    match frame.filter(|f| f.len() == FRAME_BYTES) {
        Some(frame) => {
            w.u32(FRAME_SIDE).u32(FRAME_SIDE);
            w.bytes(frame);
        }
        None => {
            w.u32(0).u32(0);
        }
    }
    w.0
}

/// The save-info screenshot's side (gdX = gdY), and its byte count (128 * 128 * 3).
const FRAME_SIDE: u32 = 128;
pub const FRAME_BYTES: usize = 128 * 128 * 3;

/// The whole save: outer chunks `0x1C`, `0x2F`, `0x24` (the dump and `DB.sav`, in file-name
/// order) and `0x1B5A`.
pub fn build_save(i: &FreshInputs<'_>, overrides: &Overrides) -> Result<Vec<u8>, SaveGameError> {
    build_save_with_dumps(i, overrides, &[])
}

/// [`build_save`] with the platform dumps of the maps visited besides the current one carried in
/// the `0x1B5A` trailer (CAMPAIGN-01-09, SAVE-01-T8).
pub fn build_save_with_dumps(
    i: &FreshInputs<'_>,
    overrides: &Overrides,
    dumps: &[crate::platform::PlatformDump],
) -> Result<Vec<u8>, SaveGameError> {
    let dump_name = i.spec.dump_name();
    let mut table = overlay(dump_chunks(i)?, &overrides.dump);
    // The live camera (CAM-01-10): the app's view replaces the default block. A writer without a
    // camera keeps the default, so the chunk set stays the one the retail start save has.
    if let Some(payload) = overrides.camera.as_deref() {
        match table
            .iter_mut()
            .find(|c| c.id == camera::CHUNK && c.slot == 0)
        {
            Some(c) => c.payload = payload.to_vec(),
            None => table.push(ChunkOut::new(
                camera::CHUNK,
                camera::VERSION,
                payload.to_vec(),
            )),
        }
    }
    // The engine's own selection and control-group chunks (0x1388 v2 slot 0, 0x1389 v1 slots
    // 1..=7; SAVE-01-T61): the live lists replace the empty default lists of the start save.
    if let Some(ui) = &overrides.ui {
        for (base, slot, version, payload) in ui.chunks() {
            match table.iter_mut().find(|c| c.id == base && c.slot == slot) {
                Some(c) => c.payload = payload,
                None => table.push(ChunkOut::slotted(base, slot, version, payload)),
            }
        }
    }
    let dump = container(&table, true)?;
    let db = container(&overlay(db_chunks(i), &overrides.db), true)?;
    let mut files = vec![(dump_name.clone(), dump), ("DB.sav".to_string(), db)];
    files.sort_by_key(|(n, _)| n.to_ascii_lowercase());

    let mut outer = Vec::new();
    let mut name = Wr::default();
    name.wstr(&dump_name);
    outer.push(ChunkOut::new(0x1C, 2, name.0));
    outer.push(ChunkOut::new(
        0x2F,
        1,
        save_info(i, overrides.frame.as_deref()),
    ));
    for (slot, (file, bytes)) in files.into_iter().enumerate() {
        let mut payload = vec![0u8; NAME_FIELD];
        for (dst, src) in payload.iter_mut().zip(file.bytes().take(NAME_FIELD - 1)) {
            *dst = src;
        }
        payload.extend_from_slice(&bytes);
        outer.push(ChunkOut::slotted(
            0x24,
            u16::try_from(slot).unwrap_or(u16::MAX),
            1,
            payload,
        ));
    }
    outer.push(ChunkOut::new(
        crate::platform::TRAILER_CHUNK,
        1,
        crate::platform::write_outer_payload_with(
            &[0; 4],
            dumps,
            &crate::extras::capture_full(
                i.world,
                overrides.prologue.as_deref().unwrap_or(&[]),
                overrides.seats.as_deref().unwrap_or(&[]),
                overrides.groups.as_deref().unwrap_or(&[]),
                crate::extras::Skip::default(),
            ),
        )?,
    ));
    container(&outer, false)
}

// ---------------------------------------------------------------------------
// comparison with a reference save
// ---------------------------------------------------------------------------

/// How one chunk of a written save compares with the reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChunkVerdict {
    /// Same version and same decoded bytes.
    Identical,
    /// Both have it; the payload or the version differs.
    Differs {
        ours: usize,
        theirs: usize,
        /// Offset of the first differing byte (the shorter length when one is a prefix).
        first_diff: usize,
        /// Bytes that differ within the common length.
        differing: usize,
    },
    /// The reference has it, ours does not.
    Missing { theirs: usize },
    /// Ours has it, the reference does not.
    Extra { ours: usize },
}

/// One row of the comparison: where the chunk lives (`outer`, a dump name) and which chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkRow {
    pub container: String,
    pub id: u16,
    pub slot: u16,
    pub version: u16,
    pub verdict: ChunkVerdict,
}

fn verdict(ours: Option<&sf_save::SaveChunk>, theirs: Option<&sf_save::SaveChunk>) -> ChunkVerdict {
    match (ours, theirs) {
        (Some(a), Some(b)) => {
            if a.version == b.version && a.payload == b.payload {
                return ChunkVerdict::Identical;
            }
            let common = a.payload.len().min(b.payload.len());
            let first = a
                .payload
                .iter()
                .zip(&b.payload)
                .position(|(x, y)| x != y)
                .unwrap_or(common);
            let differing = a
                .payload
                .iter()
                .zip(&b.payload)
                .filter(|(x, y)| x != y)
                .count();
            ChunkVerdict::Differs {
                ours: a.payload.len(),
                theirs: b.payload.len(),
                first_diff: first,
                differing,
            }
        }
        (None, Some(b)) => ChunkVerdict::Missing {
            theirs: b.payload.len(),
        },
        (Some(a), None) => ChunkVerdict::Extra {
            ours: a.payload.len(),
        },
        (None, None) => ChunkVerdict::Identical,
    }
}

/// Compare a written save with a reference save chunk by chunk: the outer chunks, then every
/// chunk of every dump both files hold (by file name).
pub fn compare_saves(ours: &[u8], reference: &[u8]) -> Result<Vec<ChunkRow>, SaveGameError> {
    let a = SaveFile::parse(ours).map_err(|e| SaveGameError::Container(e.to_string()))?;
    let b = SaveFile::parse(reference).map_err(|e| SaveGameError::Container(e.to_string()))?;
    let mut rows = Vec::new();
    let mut keys: Vec<(u16, u16)> = Vec::new();
    for c in a.chunks.iter().chain(b.chunks.iter()) {
        if c.base_id != 0x24 && !keys.contains(&(c.base_id, c.slot)) {
            keys.push((c.base_id, c.slot));
        }
    }
    for (id, slot) in keys {
        let x = a.chunks.iter().find(|c| c.base_id == id && c.slot == slot);
        let y = b.chunks.iter().find(|c| c.base_id == id && c.slot == slot);
        rows.push(ChunkRow {
            container: "outer".into(),
            id,
            slot,
            version: x.or(y).map_or(0, |c| c.version),
            verdict: verdict(x, y),
        });
    }
    let mut names = a.dump_names();
    for n in b.dump_names() {
        if !names.iter().any(|m| m.eq_ignore_ascii_case(&n)) {
            names.push(n);
        }
    }
    for name in names {
        let da = a.dump(&name).ok();
        let db = b.dump(&name).ok();
        let mut dkeys: Vec<(u16, u16)> = Vec::new();
        for c in da
            .iter()
            .flat_map(|d| d.chunks.iter())
            .chain(db.iter().flat_map(|d| d.chunks.iter()))
        {
            if !dkeys.contains(&(c.base_id, c.slot)) {
                dkeys.push((c.base_id, c.slot));
            }
        }
        // Reference order first, then what only ours has.
        if let Some(d) = &db {
            let order: Vec<(u16, u16)> = d.chunks.iter().map(|c| (c.base_id, c.slot)).collect();
            dkeys.sort_by_key(|k| order.iter().position(|o| o == k).unwrap_or(usize::MAX));
        }
        for (id, slot) in dkeys {
            let x = da.as_ref().and_then(|d| d.chunk(id, slot));
            let y = db.as_ref().and_then(|d| d.chunk(id, slot));
            rows.push(ChunkRow {
                container: name.clone(),
                id,
                slot,
                version: x.or(y).map_or(0, |c| c.version),
                verdict: verdict(x, y),
            });
        }
    }
    Ok(rows)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use sf_game::{JobTable, MapGrid};
    use std::path::Path;

    /// SAVE-01-16 / UI-01-305: the kit words go into the game-start data and come back;
    /// a cut payload reads as nothing.
    #[test]
    fn the_game_info_chunk_keeps_the_kit_words() {
        for kit in [
            GameKit::default(),
            GameKit {
                premade: true,
                kit: 2,
            },
        ] {
            let chunk = game_info_chunk("Gareth", kit);
            assert_eq!(read_game_kit(&chunk.payload), Some(kit));
        }
        let chunk = game_info_chunk("Gareth", GameKit::default());
        assert_eq!(
            read_game_kit(chunk.payload.get(..12).unwrap_or_default()),
            None
        );
    }

    fn spec() -> FreshSpec {
        FreshSpec {
            player: "Grarg".into(),
            map_path: "map\\Campaign\\000_Greyfell.map".into(),
            label: "QUICKSAVE".into(),
            timestamp: 7,
            avatar: None,
        }
    }

    fn bare_save(over: &Overrides) -> SaveFile {
        let world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let doc = MapDocument::default();
        let spec = spec();
        let inputs = FreshInputs {
            world: &world,
            doc: &doc,
            database: None,
            spec: &spec,
        };
        SaveFile::parse(&build_save(&inputs, over).unwrap()).unwrap()
    }

    #[test]
    fn a_deposit_the_world_added_gets_its_packet_in_the_dump() {
        // A map dump (item 0x12/0x18 of `chunk_xdata`): the map's prop row keeps its packet, and
        // a tree the world grew after the map gets a row with a packet of the pool's next id -
        // the deposit's amount, max and size (0x006C0260/0x006C0560), so it comes back whole.
        let mut p = Placements {
            objects: vec![ObjectRow {
                id: 1,
                kind: 803,
                x: 10,
                y: 10,
                data_packet: 1,
                angle: 0,
                flags: 0,
                rect: [0; 4],
            }],
            xdata: [(1u16, [0u8; 32])].into_iter().collect(),
            start_object: 0,
            regrowing: Vec::new(),
            fractions: None,
            specials: Vec::new(),
        };
        let mut w = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let cell = sf_game::Cell::new(10, 10);
        w.map_objects.place_at(
            1,
            sf_game::objects::MapObject {
                id: 1,
                kind: 803,
                cell,
                angle: 0,
                script_id: 0,
                xdata: Default::default(),
                dialog: false,
            },
        );
        let tree_cell = sf_game::Cell::new(5, 5);
        w.map_objects.place_at(
            7,
            sf_game::objects::MapObject {
                id: 7,
                kind: 0x205,
                cell: tree_cell,
                angle: 30,
                script_id: 0,
                xdata: Default::default(),
                dialog: false,
            },
        );
        let mut o = sf_game::rts::ResourceObject::placed(0x205, tree_cell, 30, 80);
        o.amount = 65;
        w.rts.objects.resources.insert(7, o);
        carry_world_objects(&mut p, &w, None, None);
        let row = p
            .objects
            .iter()
            .find(|r| r.id == 7)
            .expect("the tree's row");
        assert_eq!(
            (row.kind, row.data_packet),
            (0x205, 2),
            "the pool's next id"
        );
        let packet = p.xdata.get(&row.data_packet).expect("the packet");
        assert_eq!(
            u16::from_le_bytes([packet[10], packet[11]]),
            80,
            "max (0x0C)"
        );
        assert_eq!(
            u16::from_le_bytes([packet[12], packet[13]]),
            65,
            "amount (0x0D)"
        );
        assert_eq!(
            u16::from_le_bytes([packet[14], packet[15]]),
            100,
            "size (7)"
        );
        assert_eq!(p.objects.len(), 2, "the prop row stays");
        assert!(p.xdata.contains_key(&1), "the prop's packet stays");
    }

    #[test]
    fn names_follow_the_retail_spelling() {
        let s = spec();
        assert_eq!(s.dump_name(), "000_Greyfell.sav");
        assert_eq!(s.short_map_path(), "Campaign\\000_Greyfell");
        assert_eq!(
            retail_map_path(Path::new(
                "D:/x/unpacked/map/Campaign3/P201_Blackwater_Coast.map"
            )),
            "map\\Campaign3\\P201_Blackwater_Coast.map"
        );
        // The install's folder is lower case; the engine writes it capitalised.
        assert_eq!(
            retail_map_path(Path::new("D:/x/gamefiles/map/campaign/000_Greyfell.map")),
            "map\\Campaign\\000_Greyfell.map"
        );
        assert_eq!(
            retail_map_path(Path::new("elsewhere/test.map")),
            "map\\Campaign\\test.map"
        );
    }

    #[test]
    fn hex_literals_read_pairs_and_skip_spaces() {
        assert_eq!(hex("00 ff 1A"), vec![0x00, 0xFF, 0x1A]);
        assert_eq!(hex("abc"), vec![0xAB]);
    }

    #[test]
    fn a_container_reads_back_with_its_slots_and_sizes() {
        let chunks = vec![
            ChunkOut::new(0x1C, 2, vec![1, 2, 3]),
            ChunkOut::slotted(0x1389, 3, 1, Vec::new()),
        ];
        for compressed in [false, true] {
            let bytes = container(&chunks, compressed).unwrap();
            let file = sf_io::chunkfile::ChunkFile::parse(&bytes).unwrap();
            assert_eq!(file.len(), 2);
            let d = file.descriptor(1).unwrap();
            assert_eq!((d.base_id(), d.slot(), d.version), (0x1389, 3, 1));
            assert_eq!(d.is_compressed(), compressed);
            assert_eq!(file.payload_at(0, &bytes).unwrap(), vec![1, 2, 3]);
            assert!(file.payload_at(1, &bytes).unwrap().is_empty());
            let h = file.header();
            assert_eq!((h.x, h.y), (1, 0xA1));
        }
    }

    #[test]
    fn an_override_replaces_a_chunk_or_appends() {
        let table = vec![
            ChunkOut::new(1, 1, vec![1]),
            ChunkOut::slotted(2, 4, 1, vec![2]),
        ];
        let out = overlay(
            table,
            &[ChunkOut::new(1, 9, vec![9]), ChunkOut::new(2, 1, vec![7])],
        );
        assert_eq!(out.len(), 3);
        assert_eq!((out[0].version, out[0].payload.clone()), (9, vec![9]));
        assert_eq!(out[1].payload, vec![2]);
        assert_eq!(out[2].slot, 0);
    }

    /// The fallback rect (no footprint catalogue): ours, pinned only so a save written without
    /// the tables stays plausible. The engine's own rect rule is `footprint_rect` (the corpus
    /// test `sf-game/tests/monument_data.rs` checks it against the retail save).
    #[test]
    fn the_fallback_special_rect_spans_the_cell_it_faces() {
        assert_eq!(
            special_rect_estimate(0x301, 62, 249, 110),
            [62, 249, 62, 250]
        );
        assert_eq!(
            special_rect_estimate(0x301, 419, 285, 55),
            [419, 285, 420, 286]
        );
        assert_eq!(
            special_rect_estimate(0x301, 187, 293, 0),
            [187, 293, 188, 293]
        );
        assert_eq!(
            special_rect_estimate(0x303, 194, 293, 334),
            [189, 288, 199, 298]
        );
    }

    #[test]
    fn a_bare_world_gets_the_full_chunk_table() {
        let file = bare_save(&Overrides::default());
        assert_eq!(file.dump_names(), vec!["000_Greyfell.sav", "DB.sav"]);
        let dump = file.dump("000_Greyfell.sav").unwrap();
        let ids: Vec<(u16, u16)> = dump.chunks.iter().map(|c| (c.base_id, c.slot)).collect();
        // The order of SAVE-01-08, then the session's second half.
        assert_eq!(ids.first(), Some(&(0x1C, 0)));
        assert_eq!(ids.last(), Some(&(0x138C, 0)));
        for need in [0x1A, 0x12, 0x0A, 0x10, 0x09, 0x15, 0x34, 0x1770, 0xFA2] {
            assert!(ids.iter().any(|(id, _)| *id == need), "chunk {need:#x}");
        }
        let db = file.dump("DB.sav").unwrap();
        assert!(db.chunk(0x7D0, 0).is_some_and(|c| c.payload.len() == 212));
        // The clock chunk holds the new-game random stream at step 0.
        let clock = dump.chunk(0x09, 0).unwrap();
        let (rng, step) = savegame::read_clock(&clock.payload).unwrap();
        assert_eq!((rng, step), (sf_game::GameRng::new_game(), 0));
    }

    #[test]
    fn the_weather_chunk_holds_the_world_s_scheduler() {
        // A map that has just loaded has not rolled yet: the constructor's `{0, 0, 600, 1800}`.
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let out = chunk_stamps(&world);
        assert_eq!((out.id, out.version, out.payload.len()), (0x2B, 1, 17));
        let (scheduler, roll) = savegame::read_weather(&out.payload).unwrap();
        assert_eq!((scheduler.last_roll_step, scheduler.next_roll_step), (0, 0));
        assert_eq!((scheduler.min_spacing, scheduler.max_spacing), (600, 1800));
        assert_eq!(roll, 0);

        // A game that has run writes its own last and next roll step and the last stage-9 draw.
        world.weather.roulette = vec![0, 0, 0, 70, 30];
        world.tick = 1338;
        world.weather_roll = 71;
        assert!(world.weather.step(1338, world.weather_roll).is_some());
        let out = chunk_stamps(&world);
        let (scheduler, roll) = savegame::read_weather(&out.payload).unwrap();
        assert_eq!(scheduler.last_roll_step, 1338);
        assert_eq!(scheduler.next_roll_step, world.weather.next_roll_step);
        assert_eq!(scheduler.next_roll_step, 1338 + 300 + 600 + 12);
        assert_eq!(roll, 71);
    }

    #[test]
    fn an_override_reaches_the_file() {
        let over = Overrides {
            dump: vec![ChunkOut::new(0x1770, 13, vec![9; 12])],
            db: vec![ChunkOut::new(0x7F5, 3, vec![8; 6])],
            frame: None,
            prologue: None,
            seats: None,
            groups: None,
            camera: None,
            ui: None,
        };
        let file = bare_save(&over);
        let dump = file.dump("000_Greyfell.sav").unwrap();
        assert_eq!(dump.chunk(0x1770, 0).unwrap().payload, vec![9; 12]);
        let db = file.dump("DB.sav").unwrap();
        assert_eq!(db.chunk(0x7F5, 0).unwrap().payload, vec![8; 6]);
    }

    /// SAVE-01-T61: a fresh save's overrides put the live selection and groups into the engine's
    /// own chunks 0x1388 v2 slot 0 and 0x1389 v1 slots 1..=7.
    #[test]
    fn a_fresh_save_writes_the_selection_and_groups_chunks() {
        use crate::retailselect::{list_payload, selection_payload, UiChunks};
        let ui = UiChunks {
            selection: crate::Selected::Building(3),
            groups: vec![vec![1, 2]],
        };
        let over = Overrides {
            ui: Some(ui),
            ..Overrides::default()
        };
        let file = bare_save(&over);
        let dump = file.dump("000_Greyfell.sav").unwrap();
        let sel = dump.chunk(0x1388, 0).unwrap();
        assert_eq!(sel.version, 2);
        assert_eq!(
            sel.payload,
            selection_payload(&crate::Selected::Building(3))
        );
        for (slot, want) in [
            (1u16, list_payload(&[])),
            (2, list_payload(&[1, 2])),
            (3, list_payload(&[])),
            (7, list_payload(&[])),
        ] {
            let c = dump.chunk(0x1389, slot).unwrap();
            assert_eq!(c.version, 1);
            assert_eq!(c.payload, want, "slot {slot}");
        }
    }
}
