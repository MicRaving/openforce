// SPDX-License-Identifier: GPL-3.0-or-later
//! The authored acceptance suite for `sf-save`: the documented layout, the golden field
//! values, the coverage partition, the two writers, negative controls and a fuzz target.
//!
//! Every test here runs **without a corpus**: the save images are built by
//! [`Image::char_save`] from the documented layout, compressed with a hand-rolled
//! stored-block zlib writer ([`zlib_stored`]) so the compressed path is exercised too.
//! The counterpart over the real retail saves is `tests/save_corpus.rs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_save::charsave::{
    ABILITY_OFFSET, ABILITY_SLOT_COUNT, BASE_STATS_COUNT, BASE_STATS_OFFSET, HERO_BLOCK_BYTES,
    HERO_NAME_BYTES, HERO_NAME_OFFSET, ITEM_ID_LANE, ITEM_ID_OFFSET, ITEM_RECORD_BYTES, ITEM_WORDS,
    MAX_ITEM_RECORDS,
};
use sf_save::coverage::{gaps, seal, Span, SpanKind};

use sf_save::mapinfo::{
    EquipmentEdit, GdFramePolicy, GdGrid, MapInfo, EQUIPMENT_BLOCK_BYTES, EQUIPMENT_SLOT_COUNT,
    GD_GRID, GD_STATE_BYTES,
};
use sf_save::playerdb::InventoryEquipEdit;
use sf_save::save::{SaveFile, SaveKind};
use sf_save::{HeroPatch, RawRecord};

// ---------------------------------------------------------------------------
// a minimal zlib stream writer (stored DEFLATE blocks), so tests need no codec crate
// ---------------------------------------------------------------------------

/// A zlib stream (`78 01` + stored blocks + big-endian Adler-32) that any inflater accepts.
///
/// This is deliberately *not* a compressor: it is the shortest way to put a valid zlib
/// stream around a payload so the compressed chunk path — descriptor `flags` bit 0,
/// `decompressedSize`, the store-then-inflate round trip — is exercised without pulling a
/// dependency into the test suite.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut at = 0usize;
    if data.is_empty() {
        out.push(0x01); // final, stored, empty
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(!0u16).to_le_bytes());
    }
    while at < data.len() {
        let take = (data.len() - at).min(0xFFFF);
        let last = at + take >= data.len();
        out.push(if last { 0x01 } else { 0x00 });
        out.extend_from_slice(&(take as u16).to_le_bytes());
        out.extend_from_slice(&(!(take as u16)).to_le_bytes());
        out.extend_from_slice(data.get(at..at + take).unwrap_or(&[]));
        at += take;
    }
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for byte in data {
        a = (a.wrapping_add(u32::from(*byte))) % 65_521;
        b = (b.wrapping_add(a)) % 65_521;
    }
    // zlib's trailer is one 4-byte big-endian Adler-32: (b << 16) | a.
    let adler = (b << 16) | a;
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

/// A `wstr` as stored: `u32` count + UTF-16LE units, no terminator.
fn wstr(units: &[u16]) -> Vec<u8> {
    let mut out = (units.len() as u32).to_le_bytes().to_vec();
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

/// UTF-16LE units of an ASCII string.
fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// A path-shaped UTF-16LE string, the way the engine writes it.
fn path_units(s: &str) -> Vec<u16> {
    s.chars().map(|c| c as u16).collect()
}

// ---------------------------------------------------------------------------
// synthetic image builder
// ---------------------------------------------------------------------------

/// Chunk-level facts used to build and later re-locate the golden hero block.
#[allow(dead_code)]
struct ChunkPlacement {
    hero_at: usize,
    count_at: usize,
    items_at: usize,
    chunk_index: usize,
}

/// The golden char save path, as the retail game writes it (68 UTF-16LE units; the account name is
/// a stand-in of the same length).
const GOLDEN_PATH: &str =
    "C:\\Users\\hero1\\Documents\\SpellForce\\save\\char\\MicRaving~AUTOSAVE.sav";

/// A synthetic save image plus where its hero block sits, so a test can corrupt exactly
/// the byte it means to.
#[allow(dead_code)]
struct Image {
    bytes: Vec<u8>,
    placement: ChunkPlacement,
    hero_offset_in_payload: usize,
    payload_len: usize,
}

impl Image {
    /// The `0x1B59` payload with a given hero block, for a test that wants to corrupt
    /// exactly one field.
    fn char_payload(hero: &[u8; HERO_BLOCK_BYTES], item_count: u32) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&wstr(&units("MicRaving~AUTOSAVE")));
        payload.extend_from_slice(&wstr(&path_units(GOLDEN_PATH)));
        payload.extend_from_slice(&1_785_963_122u32.to_le_bytes()); // timestamp
        payload.extend_from_slice(&0u16.to_le_bytes());
        payload.extend_from_slice(&1u32.to_le_bytes());
        payload.extend_from_slice(&0u32.to_le_bytes());
        payload.push(0);
        payload.extend_from_slice(hero);
        payload.extend_from_slice(&item_count.to_le_bytes());
        for i in 0..item_count {
            let mut rec = [0u8; ITEM_RECORD_BYTES];
            rec[0] = 0x01;
            rec[1] = 0x1A;
            rec[2] = (i & 0xFF) as u8;
            rec[3] = ((i >> 8) & 0xFF) as u8;
            rec[4] = 0x50;
            rec[5] = 0x11;
            rec[6] = 0x01;
            rec[7] = 0x00;
            rec[8] = 0x00;
            rec[9] = 0x5B;
            payload.extend_from_slice(&rec);
        }
        payload
    }

    /// A char save with the documented layout and the M11 golden field values.
    ///
    /// The golden values used here are the ones **measured in this repo's corpus copy** of
    /// `MicRaving~AUTOSAVE.sav` (XP 1,404,262 and copper 6,868), not the ones the parent
    /// base records from the archived snapshot (1,404,214 / 6,724). The divergence is
    /// reported in `evidence/wave-e-11-report.md` §6 and asserted by
    /// `tests/save_corpus.rs::golden_documented_values_differ_from_the_corpus_copy`.
    fn char_save(header_y: u32, item_count: u32) -> Self {
        let hero = Self::hero_block();
        let payload = Self::char_payload(&hero, item_count);
        let hero_at =
            payload.len() - HERO_BLOCK_BYTES - 4 - item_count as usize * ITEM_RECORD_BYTES;
        Self {
            bytes: Self::container(
                header_y,
                &[(0x0000_1B59, 8, &payload), (0x0000_1B5A, 1, &[0u8; 4])],
            ),
            placement: ChunkPlacement {
                hero_at,
                count_at: hero_at + HERO_BLOCK_BYTES,
                items_at: hero_at + HERO_BLOCK_BYTES + 4,
                chunk_index: 0,
            },
            hero_offset_in_payload: hero_at,
            payload_len: payload.len(),
        }
    }

    /// The 212-byte hero block with the golden values and the documented unknowns.
    fn hero_block() -> [u8; HERO_BLOCK_BYTES] {
        let mut h = [0u8; HERO_BLOCK_BYTES];
        h[0..4].copy_from_slice(&100u32.to_le_bytes()); // +0x00, meaning unknown
        h[0x04] = 43; // level
        for (i, u) in units("MicRaving").into_iter().enumerate() {
            let at = HERO_NAME_OFFSET + i * 2;
            h[at..at + 2].copy_from_slice(&u.to_le_bytes());
        }
        // +0x55 triplet, repeated at +0x5D.
        for base in [0x55usize, 0x5D] {
            h[base..base + 4].copy_from_slice(&6666u32.to_le_bytes());
            h[base + 4..base + 6].copy_from_slice(&146u16.to_le_bytes());
            h[base + 6..base + 8].copy_from_slice(&385u16.to_le_bytes());
        }
        // +0x9F = 1, meaning unknown.
        h[0x9F..0xA1].copy_from_slice(&1u16.to_le_bytes());
        h[0xA1..0xA5].copy_from_slice(&6868u32.to_le_bytes()); // copper (measured)
        h[0xA5..0xA9].copy_from_slice(&7045u32.to_le_bytes()); // silver
        h[0xA9..0xAD].copy_from_slice(&19110u32.to_le_bytes()); // gold
        h[0xB5..0xB9].copy_from_slice(&1u32.to_le_bytes()); // meaning unknown
        h[0xB9..0xBD].copy_from_slice(&1_404_262u32.to_le_bytes()); // XP (measured)
        h[0xBD] = 9; // ability points
        h[0xBF] = 9; // stat points
                     // +0xC1 tail, kept verbatim: 13 zero bytes then a u32 and a u16.
        h
    }

    /// A v3 container with the given chunks, each zlib-compressed.
    fn container(header_y: u32, chunks: &[(u32, u16, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes()); // version
        out.extend_from_slice(&1u32.to_le_bytes()); // header X
        out.extend_from_slice(&header_y.to_le_bytes()); // header Y = fileType
        out.extend_from_slice(&0u32.to_le_bytes());
        for (id, version, payload) in chunks {
            let stored = zlib_stored(payload);
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes()); // flags bit 0: zlib
            out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&stored);
        }
        out
    }

    /// A char save whose `0x1B59` payload is otherwise the golden one but whose hero block
    /// is the supplied one — how the field-map probe builds a targeted corruption.
    fn char_save_with_hero(header_y: u32, hero: &[u8; HERO_BLOCK_BYTES], item_count: u32) -> Self {
        let payload = Self::char_payload(hero, item_count);
        let hero_at =
            payload.len() - HERO_BLOCK_BYTES - 4 - item_count as usize * ITEM_RECORD_BYTES;
        Self {
            bytes: Self::container(
                header_y,
                &[(0x0000_1B59, 8, &payload), (0x0000_1B5A, 1, &[0u8; 4])],
            ),
            placement: ChunkPlacement {
                hero_at,
                count_at: hero_at + HERO_BLOCK_BYTES,
                items_at: hero_at + HERO_BLOCK_BYTES + 4,
                chunk_index: 0,
            },
            hero_offset_in_payload: hero_at,
            payload_len: payload.len(),
        }
    }
    /// A map save with the `0x1C` / `0x2F` / `0x24` inventory and a real GD state block.
    ///
    /// `gd_x`/`gd_y` are parameters so the reader's grid refusal can be tested with the
    /// same image builder rather than by corrupting a compressed payload in place.
    fn map_save_with(gd_x: u32, gd_y: u32) -> Self {
        let info = Self::save_info(gd_x, gd_y);

        let name = wstr(&units("P209_Kathai.sav"));
        // The 63-byte prefix the retail `0x24` payloads start with: a NUL-padded name then
        // the nested container magic at offset 63.
        let nested_prefix = b"P209_Kathai.sav\0";
        let mut nested_payload = nested_prefix.to_vec();
        let pad = vec![0u8; 63usize.saturating_sub(nested_prefix.len())];
        nested_payload.extend_from_slice(&pad);
        nested_payload.extend_from_slice(&Self::container(0x9A, &[(0x0000_07D0, 6, &[7u8; 212])]));

        let bytes = Self::container(
            0xA1,
            &[
                (0x0000_001C, 2, &name),
                (0x0000_002F, 1, &info),
                (0x0000_0024, 1, &nested_payload),
            ],
        );
        Self {
            bytes,
            placement: ChunkPlacement {
                hero_at: 0,
                count_at: 0,
                items_at: 0,
                chunk_index: 0,
            },
            hero_offset_in_payload: 0,
            payload_len: 0,
        }
    }

    /// The `0x2F` save-info payload, shared by the map-image builders.
    ///
    /// The block length follows the two grid words (`gdX × gdY × 3`), so `map_save_with(0, 0)`
    /// builds the retail "captured no frame" encoding and `map_save_with(128, 128)` builds a
    /// real 49,152-byte export.
    fn save_info(gd_x: u32, gd_y: u32) -> Vec<u8> {
        let mut info = Vec::new();
        info.push(44u8); // save-format version
        info.extend_from_slice(&wstr(&path_units("Campaign3\\P209_Kathai")));
        info.extend_from_slice(&wstr(&units("AUTOSAVE")));
        info.extend_from_slice(&1_786_006_166u32.to_le_bytes());
        info.push(0);
        info.push(0);
        info.extend_from_slice(&1u16.to_le_bytes());
        for value in [
            4501u16, 4484, 3511, 4448, 4469, 0, 4467, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ] {
            info.extend_from_slice(&value.to_le_bytes());
        }
        info.extend_from_slice(&gd_x.to_le_bytes());
        info.extend_from_slice(&gd_y.to_le_bytes());
        let state_len = (gd_x as usize)
            .saturating_mul(gd_y as usize)
            .saturating_mul(3);
        let mut state = vec![0u8; state_len];
        for (i, byte) in state.iter_mut().enumerate() {
            *byte = (i % 251) as u8;
        }
        info.extend_from_slice(&state);
        info
    }

    /// A map save whose player-DB container carries an `InventoryEquip` chunk (`0x07D7`)
    /// with one 11-byte record per `(slot, item id)` pair.
    fn map_save_with_inventory(records: &[(u16, u16)]) -> Self {
        let info = Self::save_info(GD_GRID as u32, GD_GRID as u32);
        let name = wstr(&units("P209_Kathai.sav"));

        let mut equip = Vec::new();
        for (slot, item) in records {
            equip.extend_from_slice(&100u32.to_le_bytes());
            equip.extend_from_slice(&slot.to_le_bytes());
            equip.extend_from_slice(&item.to_le_bytes());
            equip.extend_from_slice(&1u16.to_le_bytes());
            equip.push(0);
        }
        let mut nested_payload = b"P209_Kathai.sav\0".to_vec();
        nested_payload.resize(63, 0);
        nested_payload.extend_from_slice(&Self::container(
            0x9A,
            &[(0x0000_07D0, 6, &[7u8; 212]), (0x0000_07D7, 2, &equip)],
        ));

        let bytes = Self::container(
            0xA1,
            &[
                (0x0000_001C, 2, &name),
                (0x0000_002F, 1, &info),
                (0x0000_0024, 1, &nested_payload),
            ],
        );
        Self {
            bytes,
            placement: ChunkPlacement {
                hero_at: 0,
                count_at: 0,
                items_at: 0,
                chunk_index: 0,
            },
            hero_offset_in_payload: 0,
            payload_len: 0,
        }
    }

    fn map_save() -> Self {
        Self::map_save_with(GD_GRID as u32, GD_GRID as u32)
    }

    /// A map save that carries one nested GD container holding a `0x1A` lane.
    ///
    /// `lane` is the whole decoded `0x1A` payload (a square grid of five-byte records); it is
    /// stored in a slot-1 `0x24` container, which is where the engine keeps a per-map GD
    /// container, so the reader has to find it rather than have it in slot 0.
    fn map_save_with_gd_lane(lane: &[u8]) -> Self {
        Self::map_save_with_gd_lane_at(0x0000_001A, lane)
    }

    /// The same image with the lane's chunk id chosen by the caller, so a test can move it off
    /// slot 0 and show the slot filter is load-bearing.
    fn map_save_with_gd_lane_at(chunk_id: u32, lane: &[u8]) -> Self {
        let info = Self::save_info(GD_GRID as u32, GD_GRID as u32);
        let name = wstr(&units("P209_Kathai.sav"));

        let mut db = b"P209_Kathai.sav\0".to_vec();
        db.resize(63, 0);
        db.extend_from_slice(&Self::container(0x9A, &[(0x0000_07D0, 6, &[7u8; 212])]));

        let mut gd = b"P209_Kathai.map\0".to_vec();
        gd.resize(63, 0);
        gd.extend_from_slice(&Self::container(
            0x9A,
            &[(0x0000_001C, 2, &name), (chunk_id, 6, lane)],
        ));

        let bytes = Self::container(
            0xA1,
            &[
                (0x0000_001C, 2, &name),
                (0x0000_002F, 1, &info),
                (0x0000_0024, 1, &db),
                (0x0001_0024, 1, &gd),
            ],
        );
        Self {
            bytes,
            placement: ChunkPlacement {
                hero_at: 0,
                count_at: 0,
                items_at: 0,
                chunk_index: 0,
            },
            hero_offset_in_payload: 0,
            payload_len: 0,
        }
    }
    fn parse(&self) -> SaveFile {
        SaveFile::parse(&self.bytes).unwrap()
    }

    /// A map save whose one per-map GD container holds a lane, a map-path `0x1C`, and a
    /// `0x0010` unit-record stream of `cells.len()` records in the measured 604-byte form.
    ///
    /// `lane_id` lets a test move the lane off slot 0, and `unit_payload` replaces the
    /// well-formed unit stream with arbitrary bytes, so "no lane" and "no count" stay
    /// separately reachable.
    fn map_save_with_gd_parts(
        lane_id: u32,
        lane: &[u8],
        map_path: &str,
        unit_payload: &[u8],
    ) -> Self {
        let info = Self::save_info(GD_GRID as u32, GD_GRID as u32);
        let name = wstr(&units("P209_Kathai.sav"));
        let map = wstr(&units(map_path));

        let mut db = b"P209_Kathai.sav\0".to_vec();
        db.resize(63, 0);
        db.extend_from_slice(&Self::container(0x9A, &[(0x0000_07D0, 6, &[7u8; 212])]));

        let mut gd = b"P209_Kathai.map\0".to_vec();
        gd.resize(63, 0);
        gd.extend_from_slice(&Self::container(
            0x9A,
            &[
                (0x0000_001C, 2, &map),
                (lane_id, 6, lane),
                (0x0000_0010, 27, unit_payload),
            ],
        ));

        let bytes = Self::container(
            0xA1,
            &[
                (0x0000_001C, 2, &name),
                (0x0000_002F, 1, &info),
                (0x0000_0024, 1, &db),
                (0x0001_0024, 1, &gd),
            ],
        );
        Self {
            bytes,
            placement: ChunkPlacement {
                hero_at: 0,
                count_at: 0,
                items_at: 0,
                chunk_index: 0,
            },
            hero_offset_in_payload: 0,
            payload_len: 0,
        }
    }

    /// A `0x0010` unit-record payload whose `count` records declare the given cells, in the
    /// measured 604-byte form (`{u16 max_used, u32 count}`, then `x`/`y` at record `+2`).
    fn unit_payload(cells: &[(u16, u16)]) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&(cells.len() as u16).to_le_bytes());
        payload.extend_from_slice(&(cells.len() as u32).to_le_bytes());
        for (x, y) in cells {
            let mut record = vec![0u8; 604];
            record[2..4].copy_from_slice(&x.to_le_bytes());
            record[4..6].copy_from_slice(&y.to_le_bytes());
            payload.extend_from_slice(&record);
        }
        payload
    }

    /// The same stream with each record's handle (`+0`) and `UnitID` (`+40`) set.
    fn unit_payload_with(records: &[(u16, (u16, u16), u16)]) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&(records.len() as u16).to_le_bytes());
        payload.extend_from_slice(&(records.len() as u32).to_le_bytes());
        for (handle, (x, y), unit_id) in records {
            let mut record = vec![0u8; 604];
            record[0..2].copy_from_slice(&handle.to_le_bytes());
            record[2..4].copy_from_slice(&x.to_le_bytes());
            record[4..6].copy_from_slice(&y.to_le_bytes());
            record[40..42].copy_from_slice(&unit_id.to_le_bytes());
            payload.extend_from_slice(&record);
        }
        payload
    }
}

// ---------------------------------------------------------------------------
// 1. the documented layout and the golden values
// ---------------------------------------------------------------------------

#[test]
fn char_save_golden_fields_round_trip_through_the_parser() {
    let image = Image::char_save(0xA1, 599);
    let save = image.parse();
    assert_eq!(save.kind, SaveKind::Char, "a 0x1B59 chunk is a char save");
    let cs = save.char_save().expect("the hero payload decodes");
    assert_eq!(cs.name, "MicRaving~AUTOSAVE");
    assert_eq!(
        cs.path,
        "C:\\Users\\hero1\\Documents\\SpellForce\\save\\char\\MicRaving~AUTOSAVE.sav"
    );
    assert_eq!(cs.timestamp, 1_785_963_122);
    assert_eq!(
        (cs.word_zero, cs.word_one, cs.word_two, cs.byte_zero),
        (0, 1, 0, 0)
    );
    let h = &cs.hero;
    assert_eq!(h.level, 43, "level @+0x04");
    assert_eq!(h.name, "MicRaving", "name @+0x05");
    assert_eq!(
        h.name_units.len(),
        HERO_NAME_BYTES / 2,
        "40 units, NUL padded"
    );
    assert_eq!(h.xp, 1_404_262, "XP @+0xB9 (the measured corpus value)");
    assert_eq!(h.copper, 6868, "copper @+0xA1 (the measured corpus value)");
    assert_eq!(h.silver, 7045, "silver @+0xA5");
    assert_eq!(h.gold, 19110, "gold @+0xA9");
    assert_eq!(h.ability_points, 9, "ability points @+0xBD");
    assert_eq!(h.stat_points, 9, "stat points @+0xBF");
    assert_eq!(cs.item_count(), 599, "599 item records");
    assert_eq!(
        cs.offsets.trailing, 0,
        "no bytes after the last item record"
    );
    // The documented unknowns, carried and not interpreted.
    assert_eq!(h.word_0, 100);
    assert_eq!(h.head, 1);
    assert_eq!(h.word_ad, 0);
    assert_eq!((h.half_b1, h.half_b3, h.word_b5), (0, 0, 1));
    assert_eq!(h.triplet, (6666, 146, 385));
    assert!(h.triplet_is_repeated(), "repeated at +0x5D/+0x61/+0x63");
}

#[test]
fn hero_block_field_map_is_read_at_the_documented_offsets() {
    // One field at a time: change exactly one offset and assert exactly one value moves.
    // This is what pins the field map's byte offsets rather than its plausibility.
    let base = Image::char_save(0xA1, 1);
    let golden = base.parse().char_save().expect("decodes").hero.clone();

    let probe = |patch: HeroPatch| {
        let mut block = Image::hero_block();
        let _ = patch.apply(&mut block);
        let image = Image::char_save_with_hero(0xA1, &block, 1);
        let save = image.parse();
        let hero = save.char_save().expect("decodes").hero.clone();
        // The untouched hero fields must match the golden ones: only the patched bytes move.
        assert_eq!(hero.word_0, golden.word_0, "untouched field moved");
        (hero, save)
    };

    let level = probe(HeroPatch {
        level: Some(7),
        ..HeroPatch::default()
    })
    .0;
    assert_eq!(level.level, 7);
    assert_eq!(level.xp, golden.xp, "only the level moved");

    let stats = probe(HeroPatch {
        base_stats: Some([9; BASE_STATS_COUNT]),
        ..HeroPatch::default()
    })
    .0;
    assert_eq!(stats.base_stats, [9; BASE_STATS_COUNT]);
    assert_eq!(stats.level, golden.level, "only the stats moved");

    let slots = probe(HeroPatch {
        ability_slots: Some([[1, 2, 3]; ABILITY_SLOT_COUNT]),
        ..HeroPatch::default()
    })
    .0;
    assert_eq!(slots.ability_slots[0], [1, 2, 3]);
    assert_eq!(slots.ability_slots[9], [1, 2, 3]);

    // The name patch is width-preserving and takes raw units.
    let named = probe(HeroPatch {
        name_units: Some(units("Arika")),
        ..HeroPatch::default()
    })
    .0;
    assert_eq!(named.name, "Arika");
    assert_eq!(named.name_units.len(), HERO_NAME_BYTES / 2);
    assert_eq!(
        named.word_0, golden.word_0,
        "the name patch wrote only the name span"
    );
    let _ = golden;
}

#[test]
fn hero_field_offsets_match_the_documented_positions() {
    // The offsets as constants, asserted by construction: if a constant moves, the byte it
    // names moves, and this test fails.
    assert_eq!(HERO_NAME_OFFSET, 0x05);
    assert_eq!(HERO_NAME_BYTES, 0x50);
    assert_eq!(BASE_STATS_OFFSET, 0x65);
    assert_eq!(BASE_STATS_COUNT, 14);
    assert_eq!(ABILITY_OFFSET, 0x81);
    assert_eq!(ABILITY_SLOT_COUNT, 10);
    assert_eq!(
        HERO_NAME_OFFSET + HERO_NAME_BYTES,
        0x55,
        "the name ends where the triplet begins"
    );
    assert_eq!(BASE_STATS_OFFSET + BASE_STATS_COUNT * 2, ABILITY_OFFSET);
    assert_eq!(ABILITY_OFFSET + ABILITY_SLOT_COUNT * 3, 0x9F);
    assert_eq!(ITEM_RECORD_BYTES, 10);
    assert_eq!(ITEM_WORDS, 5);
}

#[test]
fn base_stat_lane_names_and_caps() {
    let save = Image::char_save(0xA1, 1).parse();
    let hero = &save.char_save().expect("decodes").hero;
    let named = hero.base_stats_named();
    assert_eq!(named.len(), 14);
    assert_eq!(named[0].0, "agility");
    assert_eq!(named[13].0, "speed_cast");
    assert!(
        hero.caps_hold(),
        "all-zero stats are within the documented caps"
    );
}

// ---------------------------------------------------------------------------
// 2. coverage
// ---------------------------------------------------------------------------

#[test]
fn coverage_is_a_total_partition_with_no_gap() {
    let save = Image::char_save(0xA1, 4).parse();
    assert!(save.coverage_is_exact(), "{:?}", save.coverage_report());
    let cs = save.char_save().expect("decodes");
    let typed: usize = cs
        .coverage
        .iter()
        .filter(|s| s.kind == SpanKind::Typed)
        .map(Span::len)
        .sum();
    let unknown: usize = cs
        .coverage
        .iter()
        .filter(|s| s.kind == SpanKind::Unknown)
        .map(Span::len)
        .sum();
    assert_eq!(
        typed + unknown,
        cs.payload.len(),
        "typed + unknown == payload"
    );
    assert_eq!(unknown, 4 * ITEM_RECORD_BYTES + 19, "items + the hero tail");
    assert!(gaps(&cs.coverage, cs.offsets.chunk_id, cs.payload.len()).is_empty());
}

#[test]
fn coverage_helpers_close_a_partial_map() {
    let spans: Vec<Span> = vec![
        Span {
            chunk_id: 0x1B59,
            start: 0,
            end: 4,
            label: "a",
            kind: SpanKind::Typed,
        },
        Span {
            chunk_id: 0x1B59,
            start: 6,
            end: 10,
            label: "b",
            kind: SpanKind::Unknown,
        },
    ];
    let sealed = seal(&spans, 0x1B59, 10);
    assert_eq!(
        sealed.len(),
        3,
        "two spans plus the sealed gap between them"
    );
    assert_eq!(sealed[0].kind, SpanKind::Typed);
    // The gap between the two spans is named and closed, not left for a third party.
    assert_eq!(
        sealed[1],
        Span {
            chunk_id: 0x1B59,
            start: 4,
            end: 6,
            label: "not decoded",
            kind: SpanKind::Unknown,
        }
    );
    assert!(gaps(&sealed, 0x1B59, 10).is_empty());
}

#[test]
fn coverage_builder_refuses_a_span_outside_the_payload() {
    let mut b = sf_save::coverage::CoverageBuilder::new();
    let err = b.typed(0x1B59, 0, 11, "oops", 10).unwrap_err();
    assert!(err.to_string().contains("outside"), "{err}");
    let err = b.unknown(0x1B59, 9, 3, "oops", 10).unwrap_err();
    assert!(err.to_string().contains("outside"), "{err}");
}

// ---------------------------------------------------------------------------
// 3. classification
// ---------------------------------------------------------------------------

#[test]
fn classification_is_decided_by_the_inventory_not_the_header_word() {
    // The parent base calls 0xA1 the char-save fileType. The retail corpus says otherwise:
    // 7 of 19 char saves carry 0x9A. Classifying on the header word would misclassify them.
    for word in [0xA1u32, 0x9A, 0x6E, 0x00] {
        let save = Image::char_save(word, 2).parse();
        assert_eq!(save.kind, SaveKind::Char, "header word 0x{word:02X}");
        if word != 0xA1 {
            assert!(
                save.notes.iter().any(|n| n.note.contains("not 0xA1")),
                "the disagreement is recorded, not silently accepted"
            );
        }
    }
    let save = Image::map_save().parse();
    assert_eq!(save.kind, SaveKind::Map);
}

#[test]
fn a_header_word_alone_never_guesses_a_class() {
    // 0xA1 in the header, no save chunk anywhere: the inventory is empty, so the answer is
    // Unknown and the bytes are preserved.
    let bytes = Image::container(0xA1, &[(0x0000_00AB, 1, &[1u8, 2, 3, 4])]);
    let save = SaveFile::parse(&bytes).unwrap();
    assert_eq!(save.kind, SaveKind::Unknown);
    assert!(save.char_save().is_none());
    assert!(save.map_info().is_none());
    assert!(save.notes.iter().any(|n| n.note.contains("class Unknown")));
    assert_eq!(
        save.reseal().unwrap(),
        bytes,
        "an unknown save still re-seals"
    );

    // A map-save inventory with a wild header word still classifies Map.
    let mut image = Image::map_save();
    image.bytes[12..16].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
    let save = SaveFile::parse(&image.bytes).unwrap();
    assert_eq!(save.kind, SaveKind::Map);
}

#[test]
fn map_save_projects_the_save_name_save_info_and_nested_container() {
    let save = Image::map_save().parse();
    assert_eq!(save.kind, SaveKind::Map);
    assert_eq!(
        save.map_name().map(|n| n.text.as_str()),
        Some("P209_Kathai.sav")
    );
    let info = save.map_info().expect("the 0x2F chunk decodes");
    assert_eq!(info.avatar_level, 44);
    assert_eq!(info.map_path.text, "Campaign3\\P209_Kathai");
    assert_eq!(info.label.text, "AUTOSAVE");
    assert_eq!(info.timestamp, 1_786_006_166);
    assert_eq!((info.gd_x, info.gd_y), (128, 128));
    // The sixteen words are the figure's equipment slots, in slot order (`mapinfo` docs):
    // slot 0 and 3..6 carry items, slot 5 is empty on this save, and 7..15 are empty.
    assert_eq!(
        info.equipment,
        [4501, 4484, 3511, 4448, 4469, 0, 4467, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(info.equipment_used(), 6);
    assert_eq!(info.equipment_item(0), Some(4501));
    assert_eq!(
        info.equipment_item(5),
        None,
        "slot 5 carries the empty marker"
    );
    assert_eq!(info.equipment_slot(5), Some(0), "the raw word is kept");
    assert_eq!(info.equipment_slot(16), None, "out of range is None");
    assert_eq!(info.equipment_item(16), None);
    assert_eq!(
        info.equipment_at + EQUIPMENT_BLOCK_BYTES + 8,
        info.gd_state_at,
        "the equipment array closes on the grid words"
    );
    assert_eq!(info.covered_len(), info.payload_len());
    let state = save.gd_state_view().expect("the GD state view");
    assert_eq!(state.len(), GD_STATE_BYTES);
    assert_eq!(state[0], 0, "the GD state block starts at its first byte");
    assert_eq!(state[3], 3, "lane byte 3");
    assert_eq!(
        save.nested.len(),
        1,
        "the nested container is confirmed by round-trip parsing"
    );
    let nested = &save.nested[0];
    assert_eq!(nested.at, 63, "a NUL-padded name then the container magic");
    assert_eq!(nested.version, 3);
    assert_eq!(nested.chunks, 1);
    assert!(save.coverage_is_exact());
}

// ---------------------------------------------------------------------------
// 4. the two writers
// ---------------------------------------------------------------------------

#[test]
fn reseal_is_byte_identical() {
    for image in [Image::char_save(0xA1, 599), Image::map_save()] {
        let save = SaveFile::parse(&image.bytes).unwrap();
        let out = save.reseal().unwrap();
        assert_eq!(out.len(), image.bytes.len(), "same length");
        assert_eq!(out, image.bytes, "same bytes");
    }
}

#[test]
fn reseal_reproduces_the_original_zlib_streams() {
    // The stored payload of an untouched chunk is the source's own zlib stream, so the
    // re-emit cannot re-compress differently.
    let image = Image::char_save(0xA1, 8);
    let save = image.parse();
    let stored_len = save.chunks[0].data_size as usize;
    assert_eq!(&save.reseal().unwrap()[20 + 16..], &image.bytes[20 + 16..]);
    assert_eq!(save.stored_payload(0).unwrap().len(), stored_len);
}

#[test]
fn write_with_hero_changes_only_the_documented_offsets() {
    let image = Image::char_save(0xA1, 599);
    let save = image.parse();
    let patch = HeroPatch {
        level: Some(44),
        ..HeroPatch::default()
    };
    let written = save.write_with_hero(&patch).unwrap();
    assert_ne!(written, image.bytes, "something changed");

    let rewritten = SaveFile::parse(&written).unwrap();
    let before = save.char_save().unwrap();
    let after = rewritten.char_save().unwrap();
    assert_eq!(after.hero.level, 44);
    assert_eq!(after.hero.xp, before.hero.xp);
    assert_eq!(after.item_count(), before.item_count());

    // Every differing byte of the decoded payload falls inside the patch's own spans.
    let touched = patch.touched();
    assert_eq!(touched, vec![(0x04, 1)], "the level patch writes one byte");
    let hero_at = before.offsets.hero_at;
    let mut diffs = 0usize;
    for (i, (a, b)) in after.payload.iter().zip(before.payload.iter()).enumerate() {
        if a != b {
            diffs += 1;
            let inside = touched
                .iter()
                .any(|(at, len)| i >= hero_at + *at && i < hero_at + at + len);
            assert!(inside, "byte {i} changed but the patch does not touch it");
        }
    }
    assert_eq!(diffs, 1, "exactly the level byte");

    // Every other chunk is byte-identical, stored bytes included.
    assert_eq!(rewritten.chunks.len(), save.chunks.len());
    for i in 1..save.chunks.len() {
        assert_eq!(
            rewritten.stored_payload(i).unwrap(),
            save.stored_payload(i).unwrap(),
            "chunk {i} was not touched and must be verbatim"
        );
    }
    let _hero_chunk = before.offsets.chunk_index;
    // The hero chunk is the one that changed, so its *stored* bytes legitimately differ (the
    // payload is re-compressed). What must hold is that its decoded payload differs from the
    // original by exactly the patched span, and every other chunk is verbatim.
    let hero_payload = SaveFile::parse(&written)
        .unwrap()
        .char_save()
        .unwrap()
        .payload
        .clone();
    assert_eq!(
        hero_payload.len(),
        before.payload.len(),
        "the hero payload keeps its length"
    );
    let mut hero_diffs = 0usize;
    for (i, (a, b)) in hero_payload.iter().zip(before.payload.iter()).enumerate() {
        if a != b {
            hero_diffs += 1;
            let inside = touched
                .iter()
                .any(|(at, len)| i >= hero_at + *at && i < hero_at + at + len);
            assert!(
                inside,
                "hero payload byte {i} changed but the patch does not touch it"
            );
        }
    }
    assert_eq!(hero_diffs, diffs, "the same bytes differ in both views");
}

#[test]
fn write_with_hero_refuses_a_non_char_save() {
    let save = Image::map_save().parse();
    let err = save.write_with_hero(&HeroPatch::default()).unwrap_err();
    assert!(err.to_string().contains("not a char save"), "{err}");
}

#[test]
fn write_with_hero_rewrites_only_one_descriptor() {
    let image = Image::char_save(0xA1, 12);
    let save = image.parse();
    let patch = HeroPatch {
        name_units: Some(units("Arika")),
        xp: Some(1_000),
        copper: Some(1),
        silver: Some(2),
        gold: Some(3),
        base_stats: Some([10; BASE_STATS_COUNT]),
        ability_slots: Some([[0xFF; 3]; ABILITY_SLOT_COUNT]),
        ability_points: Some(1),
        stat_points: Some(2),
        ..HeroPatch::default()
    };
    let written = save.write_with_hero(&patch).unwrap();
    let rewritten = SaveFile::parse(&written).unwrap();
    let before = save.char_save().unwrap();
    let after = rewritten.char_save().unwrap();
    let touched = patch.touched();

    let mut diffs = 0usize;
    for (i, (a, b)) in after.payload.iter().zip(before.payload.iter()).enumerate() {
        if a != b {
            diffs += 1;
            let inside = touched.iter().any(|(at, len)| {
                i >= before.offsets.hero_at + *at && i < before.offsets.hero_at + at + len
            });
            assert!(inside, "byte {i} changed outside the patch");
        }
    }
    assert_eq!(after.hero.name, "Arika");
    assert_eq!(after.hero.xp, 1_000);
    assert_eq!(after.hero.empty_ability_slots(), 10);
    // A patch that writes the same value is a no-op byte, so diffs <= the touched span.
    assert!(
        diffs <= touched.iter().map(|(_, l)| *l).sum::<usize>() && diffs > 0,
        "the changed bytes stay inside the touched fields"
    );
    assert!(rewritten.coverage_is_exact());
    // The descriptor set is unchanged except the hero chunk's size words.
    assert_eq!(after.offsets.chunk_index, before.offsets.chunk_index);
    assert_eq!(after.offsets.payload_len, before.offsets.payload_len);
}

// ---------------------------------------------------------------------------
// 4b. the map-save write path: the player-DB InventoryEquip edit
// ---------------------------------------------------------------------------

/// The decoded `InventoryEquip` payload of a map save's player DB, or `None`.
fn inventory_payload(save: &SaveFile) -> Option<(Vec<u8>, Vec<u8>)> {
    let db = save.player_db()?;
    let outer = save.chunks.get(db.outer_chunk_index)?.payload.clone();
    let inner = outer.get(db.nested_at..)?;
    let container = sf_io::chunkfile::ChunkFile::parse(inner).ok()?;
    let descriptor = container.descriptor(db.equip_chunk_index)?;
    let equip = container.payload(descriptor, inner).ok()?;
    Some((outer, equip))
}

#[test]
fn map_save_player_db_decodes_the_inventory_equip_records() {
    let image = Image::map_save_with_inventory(&[(0, 4432), (1, 4525), (2, 7462)]);
    let save = image.parse();
    assert_eq!(save.kind, SaveKind::Map);
    let db = save.player_db().expect("the player DB decodes");
    assert_eq!(db.record_count(), 3);
    assert_eq!(db.item_ids(), vec![4432, 4525, 7462]);
    assert!(db.heads_are_100());
    assert!(db.slots_count_in_order());
    assert!(db.constants_hold());
    assert_eq!(db.records[0].slot(), 0);
    assert_eq!(db.records[0].item_id(), Some(4432));
    assert_eq!(db.records[0].one(), 1);
    assert_eq!(db.records[0].tail(), 0);
    // A map save whose player DB has no InventoryEquip chunk has no view.
    assert!(Image::map_save().parse().player_db().is_none());
}

#[test]
fn write_with_inventory_equip_changes_only_the_item_id_and_the_edited_chunk() {
    let image = Image::map_save_with_inventory(&[(0, 4432), (1, 4525), (2, 7462)]);
    let save = image.parse();
    let (before_outer, before_equip) = inventory_payload(&save).unwrap();
    let edit = InventoryEquipEdit {
        record: 1,
        item_id: 7462,
    };
    let written = save.write_with_inventory_equip(&edit).unwrap();
    let rewritten = SaveFile::parse(&written).unwrap();
    let (after_outer, after_equip) = inventory_payload(&rewritten).unwrap();

    // The field moved and nothing else in the record table did.
    let db = rewritten.player_db().unwrap();
    assert_eq!(db.item_ids(), vec![4432, 7462, 7462]);
    assert_eq!(db.record_count(), 3);

    // The edit's span is exactly the two bytes of the item id.
    let (at, len) = edit.touched();
    assert_eq!((at, len), (11 + 6, 2));
    assert_eq!(after_equip.len(), before_equip.len());
    let mut diffs = Vec::new();
    for (i, (a, b)) in after_equip.iter().zip(before_equip.iter()).enumerate() {
        if a != b {
            diffs.push(i);
        }
    }
    assert!(!diffs.is_empty());
    for d in &diffs {
        assert!(
            edit.touches(*d),
            "byte {d} changed outside the span {at}..{}",
            at + len
        );
    }
    assert!(diffs.len() <= len);

    // The outer payload's prefix and the inner container header are verbatim; only the
    // InventoryEquip inner chunk's descriptor + stored payload may differ.
    let db_before = save.player_db().unwrap();
    assert_eq!(
        after_outer[..db_before.nested_at],
        before_outer[..db_before.nested_at]
    );
    let inner_before = &before_outer[db_before.nested_at..];
    let inner_after = &after_outer[db_before.nested_at..];
    assert_eq!(
        &inner_before[..20],
        &inner_after[..20],
        "the inner header moved"
    );

    // Every other chunk of the file is verbatim, stored bytes included.
    assert_eq!(rewritten.chunks.len(), save.chunks.len());
    for i in 0..save.chunks.len() {
        if i == db_before.outer_chunk_index {
            continue;
        }
        assert_eq!(
            rewritten.stored_payload(i).unwrap(),
            save.stored_payload(i).unwrap(),
            "chunk {i} was not touched and must be verbatim"
        );
    }
    assert_eq!(
        rewritten.reseal().unwrap(),
        written,
        "the written file re-seals to itself"
    );
    assert!(rewritten.coverage_is_exact());
}

#[test]
fn the_inventory_edit_check_catches_a_byte_outside_the_touched_span() {
    // `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: the span check above must be able to fail. A byte in another record
    // is inside the edited inner chunk (so the file-level check cannot see it) and outside
    // the edit's span (so only the payload-level check names it).
    let image = Image::map_save_with_inventory(&[(0, 4432), (1, 4525), (2, 7462)]);
    let save = image.parse();
    let (_, before_equip) = inventory_payload(&save).unwrap();
    let edit = InventoryEquipEdit {
        record: 0,
        item_id: 4525,
    };
    let written = save.write_with_inventory_equip(&edit).unwrap();

    // Plant the corruption by re-encoding the inner container with a flipped byte in
    // record 1's slot word.
    let db = save.player_db().unwrap();
    let mut tampered = before_equip.clone();
    tampered[11] ^= 0x01;
    let corrupt = rewrite_map_inner(&written, &db, &tampered);
    let reparsed = SaveFile::parse(&corrupt).unwrap();
    let (_, after_equip) = inventory_payload(&reparsed).unwrap();
    let mut diffs = Vec::new();
    for (i, (a, b)) in after_equip.iter().zip(before_equip.iter()).enumerate() {
        if a != b {
            diffs.push(i);
        }
    }
    assert!(
        diffs.iter().any(|d| !edit.touches(*d)),
        "the corrupted byte must be outside the edit's span: {diffs:?}"
    );
    assert!(diffs.contains(&11));
}

/// Re-emit a written map save with the `InventoryEquip` payload replaced, re-encoding both
/// container levels (the synthetic test's seeded corruption).
fn rewrite_map_inner(written: &[u8], db: &sf_save::PlayerDb, new_equip: &[u8]) -> Vec<u8> {
    let save = SaveFile::parse(written).unwrap();
    let outer = save.chunks[db.outer_chunk_index].payload.clone();
    let inner = outer[db.nested_at..].to_vec();
    let mut inner_container = sf_io::chunkfile::ChunkFile::parse(&inner).unwrap();
    let stored_equip = inner_container
        .set_payload(db.equip_chunk_index, new_equip)
        .unwrap();
    let mut stored: Vec<Vec<u8>> = Vec::with_capacity(inner_container.len());
    for i in 0..inner_container.len() {
        if i == db.equip_chunk_index {
            stored.push(stored_equip.clone());
            continue;
        }
        let descriptor = inner_container.descriptor(i).unwrap();
        stored.push(inner_container.stored_payload(descriptor, &inner).unwrap());
    }
    let new_inner = inner_container.write(&stored);
    let mut new_outer = outer[..db.nested_at].to_vec();
    new_outer.extend_from_slice(&new_inner);
    let mut outer_container = sf_io::chunkfile::ChunkFile::parse(written).unwrap();
    let stored_outer = outer_container
        .set_payload(db.outer_chunk_index, &new_outer)
        .unwrap();
    let mut payloads: Vec<Vec<u8>> = Vec::with_capacity(save.chunks.len());
    for i in 0..save.chunks.len() {
        if i == db.outer_chunk_index {
            payloads.push(stored_outer.clone());
            continue;
        }
        payloads.push(save.stored_payload(i).unwrap().to_vec());
    }
    outer_container.write(&payloads)
}

#[test]
fn write_with_inventory_equip_refuses_a_non_map_save() {
    let save = Image::char_save(0xA1, 4).parse();
    let err = save
        .write_with_inventory_equip(&InventoryEquipEdit {
            record: 0,
            item_id: 1,
        })
        .unwrap_err();
    assert!(err.to_string().contains("not a map save"), "{err}");
}

#[test]
fn write_with_inventory_equip_refuses_a_map_save_without_a_player_db() {
    let save = Image::map_save().parse();
    assert!(save.player_db().is_none());
    let err = save
        .write_with_inventory_equip(&InventoryEquipEdit {
            record: 0,
            item_id: 1,
        })
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("no decodable player-DB InventoryEquip"),
        "{err}"
    );
}

#[test]
fn write_with_inventory_equip_refuses_an_out_of_range_record() {
    let save = Image::map_save_with_inventory(&[(0, 4432), (1, 4525)]).parse();
    let err = save
        .write_with_inventory_equip(&InventoryEquipEdit {
            record: 2,
            item_id: 1,
        })
        .unwrap_err();
    assert!(err.to_string().contains("out of range"), "{err}");
    assert!(err.to_string().contains("2 records"), "{err}");
}

#[test]
fn an_inventory_equip_payload_that_does_not_close_on_11_byte_records_is_refused() {
    // A player-DB container whose InventoryEquip payload is 10 bytes: the view refuses it,
    // and the writer says so instead of guessing a record boundary.
    let mut nested_payload = b"P209_Kathai.sav\0".to_vec();
    nested_payload.resize(63, 0);
    nested_payload.extend_from_slice(&Image::container(0x9A, &[(0x0000_07D7, 2, &[0u8; 10])]));
    let info = Image::save_info(GD_GRID as u32, GD_GRID as u32);
    let name = wstr(&units("P209_Kathai.sav"));
    let bytes = Image::container(
        0xA1,
        &[
            (0x0000_001C, 2, &name),
            (0x0000_002F, 1, &info),
            (0x0000_0024, 1, &nested_payload),
        ],
    );
    let save = SaveFile::parse(&bytes).unwrap();
    assert_eq!(save.kind, SaveKind::Map);
    assert!(save.player_db().is_none());
    let err = save
        .write_with_inventory_equip(&InventoryEquipEdit {
            record: 0,
            item_id: 1,
        })
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("no decodable player-DB InventoryEquip"),
        "{err}"
    );
}

// ---------------------------------------------------------------------------
// 4c. the save-info equipment-slot edit (`SF_FigRecord + 0x96` inside `0x2F`)
// ---------------------------------------------------------------------------

/// The decoded `0x2F` payload of a map save, or `None`.
fn save_info_payload(save: &SaveFile) -> Option<Vec<u8>> {
    save.chunks
        .iter()
        .find(|c| c.base_id == 0x002F && c.slot == 0)
        .map(|c| c.payload.clone())
}

/// The offsets of two equal-length byte slices that differ.
fn differing_offsets(before: &[u8], after: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    for (i, (a, b)) in after.iter().zip(before.iter()).enumerate() {
        if a != b {
            out.push(i);
        }
    }
    out
}

/// Re-emit a written save with the `0x2F` payload replaced, re-encoding that one chunk so
/// the file stays a well-formed save. The seeded positive controls use this to plant a byte
/// in a region the equipment writer must leave alone.
fn rewrite_save_info(written: &[u8], new_info: &[u8]) -> Vec<u8> {
    let save = SaveFile::parse(written).expect("the written map save parses");
    let index = save
        .chunks
        .iter()
        .position(|c| c.base_id == 0x002F && c.slot == 0)
        .expect("the save-info chunk");
    let mut container = sf_io::chunkfile::ChunkFile::parse(written).unwrap();
    let stored = container.set_payload(index, new_info).unwrap();
    let mut payloads: Vec<Vec<u8>> = Vec::with_capacity(save.chunks.len());
    for i in 0..save.chunks.len() {
        if i == index {
            payloads.push(stored.clone());
            continue;
        }
        payloads.push(save.stored_payload(i).unwrap().to_vec());
    }
    container.write(&payloads)
}

#[test]
fn the_save_info_equipment_words_are_typed_item_slots() {
    let save = Image::map_save().parse();
    let info = save.map_info().expect("the 0x2F chunk decodes");
    assert_eq!(info.equipment.len(), EQUIPMENT_SLOT_COUNT);
    assert_eq!(info.equipment_used(), 6);
    // The coverage map calls the whole array typed, under its decoded name.
    let row = save
        .coverage_report()
        .into_iter()
        .find(|r| r.chunk_id == 0x002F)
        .expect("the 0x2F coverage row");
    assert!(
        row.fields.contains(&"saveinfo.equipment_item_ids"),
        "the decoded array is named in the coverage map: {:?}",
        row.fields
    );
    assert!(row.typed_bytes >= EQUIPMENT_BLOCK_BYTES);
    assert!(row.exact, "the partition still tiles the payload");
}

#[test]
fn write_with_equipment_item_changes_only_the_slot_word_and_the_save_info_chunk() {
    let image = Image::map_save();
    let save = image.parse();
    let before_info = save_info_payload(&save).unwrap();
    let info = save.map_info().unwrap();
    // Slot 5 is empty on the golden save; write a shipped item id into it.
    assert_eq!(info.equipment_item(5), None);
    let edit = EquipmentEdit {
        slot: 5,
        item_id: 4501,
    };
    let written = save.write_with_equipment_item(&edit).unwrap();
    let rewritten = SaveFile::parse(&written).unwrap();

    // The field moved.
    let after_info = save_info_payload(&rewritten).unwrap();
    assert_eq!(rewritten.map_info().unwrap().equipment_item(5), Some(4501));
    assert_eq!(rewritten.map_info().unwrap().equipment_used(), 7);
    // Every other slot is unchanged, in order.
    let before_slots = save.map_info().unwrap().equipment;
    let mut expected = before_slots;
    expected[5] = 4501;
    assert_eq!(rewritten.map_info().unwrap().equipment, expected);

    // The span is exactly the two bytes of the slot word.
    let (at, len) = edit.touched(info.equipment_at);
    assert_eq!(len, 2);
    assert_eq!(
        at,
        info.equipment_at + 5 * 2,
        "the span is equipment_at + slot * 2"
    );
    assert_eq!(after_info.len(), before_info.len(), "length-preserving");
    let diffs = differing_offsets(&before_info, &after_info);
    assert!(!diffs.is_empty(), "the slot word did not change");
    for d in &diffs {
        assert!(
            edit.touches(info.equipment_at, *d),
            "save-info byte {d} changed outside the span {at}..{}",
            at + len
        );
    }
    assert!(diffs.len() <= len);

    // Every other chunk of the file is verbatim, stored bytes included.
    assert_eq!(rewritten.chunks.len(), save.chunks.len());
    let info_index = save
        .chunks
        .iter()
        .position(|c| c.base_id == 0x002F && c.slot == 0)
        .unwrap();
    for i in 0..save.chunks.len() {
        if i == info_index {
            continue;
        }
        assert_eq!(
            rewritten.stored_payload(i).unwrap(),
            save.stored_payload(i).unwrap(),
            "chunk {i} was not touched and must be verbatim"
        );
    }
    assert_eq!(
        rewritten.reseal().unwrap(),
        written,
        "the written file re-seals to itself"
    );
    assert!(rewritten.coverage_is_exact());
}

#[test]
fn the_equipment_edit_check_catches_a_byte_outside_the_touched_span() {
    // `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: the span check above must be able to fail. A byte in the GD state
    // block is inside the re-emitted `0x2F` chunk (so the file-level check cannot see it) and
    // outside the edit's two-byte span, so only the payload-level check names it.
    let image = Image::map_save();
    let save = image.parse();
    let before_info = save_info_payload(&save).unwrap();
    let info = save.map_info().unwrap();
    let edit = EquipmentEdit {
        slot: 0,
        item_id: 4525,
    };
    let written = save.write_with_equipment_item(&edit).unwrap();
    let asked = save_info_payload(&SaveFile::parse(&written).unwrap()).unwrap();
    assert!(
        differing_offsets(&before_info, &asked)
            .iter()
            .all(|d| edit.touches(info.equipment_at, *d)),
        "the clean edit must pass the payload check before the control is trusted"
    );

    // Plant the corruption: one byte of GD state, well outside the equipment array.
    let mut tampered = asked.clone();
    let state_at = info.gd_state_at + 1_000;
    tampered[state_at] ^= 0xFF;
    let corrupt = rewrite_save_info(&written, &tampered);
    let reparsed = SaveFile::parse(&corrupt).unwrap();
    let after_info = save_info_payload(&reparsed).unwrap();
    let diffs = differing_offsets(&before_info, &after_info);
    assert!(
        diffs.iter().any(|d| !edit.touches(info.equipment_at, *d)),
        "the corrupted byte must be outside the edit's span: {diffs:?}"
    );
    assert!(diffs.contains(&state_at));

    // A byte in the campaign path text is caught the same way (a different region, same
    // check). Offset 5 is the first character of the path: its length prefix at +1 stays
    // intact, so the payload still closes and only the value moves.
    let mut tampered = asked.clone();
    tampered[5] ^= 0x01;
    let corrupt = rewrite_save_info(&written, &tampered);
    let after_info = save_info_payload(&SaveFile::parse(&corrupt).unwrap()).unwrap();
    let diffs = differing_offsets(&before_info, &after_info);
    assert!(diffs.iter().any(|d| !edit.touches(info.equipment_at, *d)));
}

#[test]
fn write_with_equipment_item_refuses_a_non_map_save() {
    let save = Image::char_save(0xA1, 4).parse();
    let err = save
        .write_with_equipment_item(&EquipmentEdit {
            slot: 0,
            item_id: 1,
        })
        .unwrap_err();
    assert!(err.to_string().contains("not a map save"), "{err}");
}

#[test]
fn write_with_equipment_item_refuses_a_map_save_without_save_info() {
    // A map-save inventory with a nested container but no `0x2F`: the editor says so.
    let mut nested_payload = b"P209_Kathai.sav\0".to_vec();
    nested_payload.resize(63, 0);
    nested_payload.extend_from_slice(&Image::container(0x9A, &[(0x0000_07D0, 6, &[7u8; 212])]));
    let name = wstr(&units("P209_Kathai.sav"));
    let bytes = Image::container(
        0xA1,
        &[(0x0000_001C, 2, &name), (0x0000_0024, 1, &nested_payload)],
    );
    let save = SaveFile::parse(&bytes).unwrap();
    assert_eq!(save.kind, SaveKind::Map);
    assert!(save.map_info().is_none());
    let err = save
        .write_with_equipment_item(&EquipmentEdit {
            slot: 0,
            item_id: 1,
        })
        .unwrap_err();
    assert!(err.to_string().contains("no decodable 0x2F"), "{err}");
}

#[test]
fn write_with_equipment_item_refuses_an_out_of_range_slot() {
    let save = Image::map_save().parse();
    let err = save
        .write_with_equipment_item(&EquipmentEdit {
            slot: EQUIPMENT_SLOT_COUNT,
            item_id: 1,
        })
        .unwrap_err();
    assert!(err.to_string().contains("out of range"), "{err}");
    assert!(err.to_string().contains("16 slots"), "{err}");
}

// ---------------------------------------------------------------------------
// 5. negative controls
// ---------------------------------------------------------------------------

#[test]
fn truncated_save_is_a_named_error() {
    let image = Image::char_save(0xA1, 599);
    let err = SaveFile::parse(&image.bytes[..image.bytes.len() - 100]).unwrap_err();
    assert!(err.to_string().contains("payload"), "{err}");
    let err = SaveFile::parse(&image.bytes[..12]).unwrap_err();
    assert!(
        err.to_string().contains("header") || err.to_string().contains("magic"),
        "{err}"
    );
}

#[test]
fn a_hero_payload_shorter_than_the_documented_block_is_an_error() {
    // 100 bytes instead of 212: the reader says so, it does not fit a smaller struct.
    let mut payload = Vec::new();
    payload.extend_from_slice(&wstr(&units("MicRaving")));
    payload.extend_from_slice(&wstr(&path_units("C:\\x.sav")));
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend_from_slice(&0u16.to_le_bytes());
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(&[0u8; 100]);
    let bytes = Image::container(0xA1, &[(0x0000_1B59, 8, &payload)]);
    let err = SaveFile::parse(&bytes).unwrap_err();
    assert!(
        err.to_string().contains("need 212 bytes, 100 remaining"),
        "the error names the shortfall: {err}"
    );
}

#[test]
fn an_item_count_past_the_payload_end_is_an_error_not_a_clamp() {
    // A count the payload cannot honour: the reader must refuse rather than read fewer
    // records and pretend.
    let mut payload = Vec::new();
    payload.extend_from_slice(&wstr(&units("MicRaving")));
    payload.extend_from_slice(&wstr(&path_units("C:\\x.sav")));
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend_from_slice(&0u16.to_le_bytes());
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(&Image::hero_block());
    payload.extend_from_slice(&9_999u32.to_le_bytes());
    payload.extend_from_slice(&[0u8; 40]);
    let bytes = Image::container(0xA1, &[(0x0000_1B59, 8, &payload)]);
    let err = SaveFile::parse(&bytes).unwrap_err();
    assert!(err.to_string().contains("9999 item records"), "{err}");
    assert!(err.to_string().contains("only 40 bytes"), "{err}");

    // And the same shape one byte short of closing: the item count runs one record past the
    // payload end. The reader refuses it — the item records are `count × 10` bytes and the
    // count is not a claim to be tolerated, it is the payload's closure.
    let mut payload = payload.clone();
    let count_at = payload.len() - 4 - 40;
    payload[count_at..count_at + 4].copy_from_slice(&5u32.to_le_bytes());
    let bytes = Image::container(0xA1, &[(0x0000_1B59, 8, &payload)]);
    let err = SaveFile::parse(&bytes).unwrap_err();
    assert!(
        err.to_string().contains("declares 5 item records"),
        "the refusal names the count: {err}"
    );
    assert!(
        err.to_string().contains("but only 40 bytes follow"),
        "the refusal names the shortfall: {err}"
    );
}

#[test]
fn a_corrupt_chunkfile_header_is_refused() {
    let image = Image::char_save(0xA1, 2);
    let mut bad = image.bytes.clone();
    bad[0] = 0xFF; // bad magic
    let err = SaveFile::parse(&bad).unwrap_err();
    assert!(err.to_string().contains("magic"), "{err}");

    let mut bad = image.bytes.clone();
    bad[4..8].copy_from_slice(&7u32.to_le_bytes()); // bad version
    let err = SaveFile::parse(&bad).unwrap_err();
    assert!(err.to_string().contains("version"), "{err}");

    // A v2 container is a real ChunkFile but not a save: refused, not reinterpreted.
    let mut v2 = image.bytes.clone();
    v2[4..8].copy_from_slice(&2u32.to_le_bytes());
    let err = SaveFile::parse(&v2).unwrap_err();
    // The version gate in `sf-save` is one of two refusals: a mutated version word
    // changes the descriptor width, so the container layer often refuses first. Both
    // are refusals - never a reinterpretation.
    assert!(
        err.to_string().contains("declares")
            || err.to_string().contains("every save uses the v3 container"),
        "{err}"
    );

    let err = SaveFile::parse(&[]).unwrap_err();
    assert!(err.to_string().contains("header"), "{err}");
}

#[test]
fn a_corrupt_zlib_payload_is_a_named_failure() {
    let image = Image::char_save(0xA1, 4);
    let mut bad = image.bytes.clone();
    // The first chunk's stored payload starts after the 20-byte header and 16-byte desc.
    let start = 36usize;
    let end = bad.len().saturating_sub(20 + 16);
    if let Some(slot) = bad.get_mut(start..end) {
        slot[3] ^= 0xFF;
        slot[9] ^= 0xFF;
    }
    let err = SaveFile::parse(&bad);
    assert!(
        err.is_err(),
        "a payload that does not inflate to its size is a failure"
    );
    if let Err(e) = err {
        assert!(
            e.to_string().contains("0x0001b59") || e.to_string().contains("inflate"),
            "{e}"
        );
    }
}

#[test]
fn a_gd_grid_that_is_not_128_is_refused_not_scaled() {
    let image = Image::map_save_with(64, 64);
    let err = SaveFile::parse(&image.bytes).unwrap_err();
    // The grid is named without depending on ASCII-vs-`×` in the message.
    assert!(
        err.to_string().contains("declares a GD grid of 64"),
        "the refusal names the grid: {err}"
    );
    assert!(
        err.to_string().contains("does not guess another size"),
        "the refusal states the preservation strategy: {err}"
    );

    // The other half: a grid word that is 128 but a state block that is too short.
    let mut image2 = Image::map_save_with(128, 128);
    let at = image2.bytes.len() - GD_STATE_BYTES / 2;
    image2.bytes.truncate(at);
    let err = SaveFile::parse(&image2.bytes).unwrap_err();
    assert!(
        err.to_string().contains("bytes after the grid words")
            || err.to_string().contains("payload")
            || err.to_string().contains("inflate"),
        "{err}"
    );
}

#[test]
fn an_empty_display_export_is_a_captured_no_frame_not_a_zero_block() {
    // D21b: three retail map saves state gdX = gdY = 0 and store nothing. The encoding is
    // what the golden save-info writer emits from a zeroed capture descriptor
    // (evidence/wave-ai-05-savecontract.md §1), so the reader accepts it.
    let image = Image::map_save_with(0, 0);
    let save = SaveFile::parse(&image.bytes).expect("a retail save that captured no frame loads");
    let info = save.map_info().expect("the save-info view");
    assert_eq!(
        (info.gd_x, info.gd_y),
        (0, 0),
        "the words are carried as written"
    );
    assert_eq!(info.gd_grid, GdGrid::Empty);
    assert!(!info.has_display_export());
    assert_eq!(
        info.gd_state_at,
        info.payload_len(),
        "the adjusted path ends exactly at the two grid words: prefix + 8 + 0 bytes"
    );

    // "No frame" is not "a block of zeros": the raw view is None and the typed view is 0x0.
    assert!(
        save.gd_state_view().is_none(),
        "an empty export is not a 49,152-byte zero block"
    );
    assert!(info.gd_state_bytes().is_empty());
    let export = save
        .display_export()
        .expect("a map save always has an export view");
    assert!(export.is_empty());
    assert_eq!((export.width(), export.height()), (0, 0));
    assert!(export.pixel(0, 0).is_none(), "0x0 has no pixel 0,0");

    // The preserved container is still exact and still re-seals byte for byte.
    assert!(
        save.coverage_is_exact(),
        "the partition still tiles the payload"
    );
    assert_eq!(save.reseal().expect("reseal"), image.bytes);

    // Negative control 1: 64x64 is not a retail encoding and is still refused by name.
    let err = SaveFile::parse(&Image::map_save_with(64, 64).bytes).unwrap_err();
    assert!(
        err.to_string().contains("declares a GD grid of 64"),
        "a size the corpus does not contain is refused: {err}"
    );

    // Negative control 2: 0x0 with a block behind it is corruption, not an empty frame — the
    // grid words say no bytes and the payload has some, and the refusal names both numbers.
    let mut payload = Image::save_info(0, 0);
    payload.extend_from_slice(&[0u8; 16]);
    let err = MapInfo::parse(0x2F, &payload).unwrap_err();
    assert!(
        err.to_string().contains("16 bytes after the grid words")
            && err.to_string().contains("exactly 0"),
        "a block behind a zero grid is refused with both lengths named: {err}"
    );

    // Negative control 3: the amendment is reversible — the pre-D21b policy refuses the very
    // encoding the retail contract accepts, by name.
    let err = MapInfo::parse_with(0x2F, &Image::save_info(0, 0), GdFramePolicy::FrameRequired)
        .unwrap_err();
    assert!(
        err.to_string().contains("empty GD grid (0×0)"),
        "FrameRequired is the old contract and still refuses these files: {err}"
    );
    // ... and under FrameRequired a real frame still parses, so the policy is narrow.
    let framed = MapInfo::parse_with(
        0x2F,
        &Image::save_info(128, 128),
        GdFramePolicy::FrameRequired,
    )
    .expect("a 128x128 frame passes the strict policy");
    assert_eq!(framed.gd_state_bytes().len(), GD_STATE_BYTES);
}

#[test]
fn an_empty_display_export_survives_a_write_and_a_read() {
    // The writer must reproduce the retail encoding, not a synthesised frame: edit one
    // equipment slot, write, re-read, and the grid words and the empty tail are intact.
    let image = Image::map_save_with(0, 0);
    let save = SaveFile::parse(&image.bytes).expect("the empty-frame save loads");
    let edit = EquipmentEdit {
        slot: 0,
        item_id: 4242,
    };
    let written = save
        .write_with_equipment_item(&edit)
        .expect("the edit writes");
    let after = SaveFile::parse(&written).expect("the written save re-reads");
    let info = after.map_info().expect("the save-info view survives");
    assert_eq!(
        (info.gd_x, info.gd_y),
        (0, 0),
        "the adjusted path keeps its words"
    );
    assert_eq!(info.gd_grid, GdGrid::Empty);
    assert_eq!(info.gd_state_at, info.payload_len());
    assert!(after.gd_state_view().is_none());
    assert!(after.display_export().expect("an export view").is_empty());
    assert_eq!(info.equipment_slot(0), Some(4242), "the edit landed");
    assert_eq!(
        after.reseal().expect("reseal"),
        written,
        "and the file is stable"
    );
    // A second write with no change is still stable: parse -> write -> parse -> write.
    let again = after
        .write_with_equipment_item(&edit)
        .expect("the idempotent write");
    assert_eq!(again, written, "an unchanged rewrite is byte-identical");

    // Negative control: the same edit on a 128x128 save keeps the frame, byte for byte. If the
    // writer had learned to drop frames, this would shrink to an empty export.
    let framed = Image::map_save_with(128, 128);
    let framed_save = SaveFile::parse(&framed.bytes).expect("the framed save loads");
    let before = framed_save
        .gd_state_view()
        .expect("a 128x128 view")
        .to_vec();
    let written = framed_save
        .write_with_equipment_item(&edit)
        .expect("the edit writes");
    let after = SaveFile::parse(&written).expect("the framed save re-reads");
    assert_eq!(after.map_info().expect("view").gd_grid, GdGrid::Square128);
    assert_eq!(
        after.gd_state_view().expect("still a frame").as_slice(),
        before.as_slice(),
        "an equipment edit does not touch the display export"
    );
}

// ---------------------------------------------------------------------------
// 6. fuzz: no panic, a Result on every path
// ---------------------------------------------------------------------------

/// A deterministic xorshift64* generator.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        (self.next_u64() % (n as u64)) as usize
    }

    fn byte(&mut self) -> u8 {
        (self.next_u64() >> 32) as u8
    }
}

/// Every public read path, applied to whatever bytes we were handed.
fn exercise(bytes: &[u8]) {
    if let Ok(save) = SaveFile::parse(bytes) {
        let _ = save.char_save();
        let _ = save.map_info();
        let _ = save.map_name();
        let _ = save.gd_state_view();
        let _ = save.display_export();
        let lanes = save.gd_main_lanes();
        for lane in &lanes {
            let _ = lane.bits_used();
            let _ = lane.max_sector();
            let _ = lane.record(0, 0);
            let figures = lane.figure_cells();
            let _ = figures.count();
            let _ = figures.at(0, 0);
            let _ = figures.agree_with(figures.cells());
        }
        for view in save.gd_map_views() {
            let _ = view.map_path.as_deref();
            let _ = view.unit_records;
            let _ = view.unit_record_cells.as_deref();
            if let (Some(lane), Some(cells)) = (&view.lane, &view.unit_record_cells) {
                let _ = lane.figure_cells().agree_with(cells.iter().copied());
            }
        }
        let _ = save.item_count();
        let variables = save.variables();
        let _ = (variables.total(), variables.known(), variables.unknown());
        let _ = variables.undecoded();
        let _ = variables.containers_by_role();
        let _ = save.coverage_report();
        let _ = save.coverage_totals();
        let _ = save.coverage_is_exact();
        let _ = save.reseal();
        let patch = HeroPatch {
            level: Some(44),
            name_units: Some(units("Arika")),
            base_stats: Some([5; BASE_STATS_COUNT]),
            ability_slots: Some([[1, 1, 1]; ABILITY_SLOT_COUNT]),
            copper: Some(1),
            silver: Some(2),
            gold: Some(3),
            xp: Some(4),
            ability_points: Some(5),
            stat_points: Some(6),
        };
        let _ = save.write_with_hero(&patch);
        let _ = save.player_db();
        let _ = save.write_with_inventory_equip(&InventoryEquipEdit {
            record: 0,
            item_id: 4432,
        });
        let _ = save.write_with_equipment_item(&EquipmentEdit {
            slot: 3,
            item_id: 4501,
        });
        let _ = sf_save::census::census_bytes(std::path::Path::new("<memory>"), bytes);
    } else {
        // A parse failure is a Result, which is the contract.
    }
}

#[test]
fn fuzz_ten_thousand_mutations_of_a_golden_char_save() {
    let image = Image::char_save(0xA1, 599);
    let mut rng = Rng::new(0x5F37_59DF_37E0_A7B1);
    let mut parsed = 0usize;
    let mut refused = 0usize;
    for _ in 0..10_000 {
        let mut bytes = image.bytes.clone();
        let mutations = 1 + rng.below(8);
        for _ in 0..mutations {
            match rng.below(10) {
                0 => {
                    // flip one bit
                    let at = rng.below(bytes.len());
                    let bit = rng.byte() % 8;
                    if let Some(slot) = bytes.get_mut(at) {
                        *slot ^= 1 << bit;
                    }
                }
                1 => {
                    // replace a byte
                    let at = rng.below(bytes.len());
                    if let Some(slot) = bytes.get_mut(at) {
                        *slot = rng.byte();
                    }
                }
                2 => {
                    // truncate
                    let cut = rng.below(bytes.len());
                    bytes.truncate(cut);
                }
                _ => {
                    let at = rng.below(bytes.len());
                    if let Some(slot) = bytes.get_mut(at) {
                        *slot = rng.byte();
                    }
                }
            }
        }
        exercise(&bytes);
        if SaveFile::parse(&bytes).is_ok() {
            parsed += 1;
        } else {
            refused += 1;
        }
    }
    // The fuzzer must be able to reach both outcomes, or it is not fuzzing.
    assert!(
        parsed > 0,
        "no mutant parsed; the fuzzer is not reaching the reader"
    );
    assert!(
        refused > 0,
        "every mutant parsed; the reader is not failing where it should"
    );
    assert_eq!(parsed + refused, 10_000);
}

#[test]
fn fuzz_a_map_save_and_a_degenerate_container() {
    for image in [Image::map_save()] {
        let mut rng = Rng::new(0x1234_5678_9ABC_DEF0);
        for _ in 0..2_000 {
            let mut bytes = image.bytes.clone();
            let at = rng.below(bytes.len());
            if let Some(slot) = bytes.get_mut(at) {
                *slot = rng.byte();
            }
            exercise(&bytes);
        }
    }
    // A header-only container and a two-byte file: both are Results.
    for bytes in [Vec::new(), vec![0x12, 0xDD], Image::container(0xA1, &[])] {
        let _ = SaveFile::parse(&bytes);
        exercise(&bytes);
    }
}

/// The `0x1A` lane parser is a *new* input domain: a corrupt nested container can reach it
/// with any length at all. Feed it lengths that are not whole records, not squares, and far
/// past the grid bound; every one must be an `Err`, and a valid one must still close.
#[test]
fn fuzz_a_gd_main_lane_parser_over_random_lengths() {
    use sf_save::gd::GdMainLane;

    let mut rng = Rng::new(0x0BAD_F00D_1234_5678);
    let mut refused = 0usize;
    let mut accepted = 0usize;
    for _ in 0..2_000 {
        // 0..20,000 bytes: the bound keeps the test fast without bounding the parser.
        let len = rng.below(20_000);
        let mut bytes = vec![0u8; len];
        for slot in bytes.iter_mut() {
            *slot = rng.byte();
        }
        let probe = bytes.clone();
        match GdMainLane::from_payload(bytes) {
            Ok(lane) => {
                accepted += 1;
                // Whatever closed must close exactly: no clamp, no padding.
                assert_eq!(lane.bytes().len(), lane.cells() * 5);
                assert_eq!(lane.bytes().len() % 5, 0);
                let _ = lane.records().count();
                // The `Figure` view and its measurement over the same random grid.
                let figures = lane.figure_cells();
                assert_eq!(
                    figures.count(),
                    lane.cells_with_flags(sf_save::gd::flag::FIGURE)
                );
                let cells: Vec<(usize, usize)> = figures.cells().collect();
                assert_eq!(cells.len(), figures.count());
                let _ = figures.agree_with(cells);
                // The `Blocked` view and its measurement over the same random grid.
                let blocked = lane.blocked_cells();
                assert_eq!(
                    blocked.count(),
                    lane.cells_with_flags(sf_save::gd::flag::BLOCKED)
                );
                assert_eq!(blocked.cells().count(), blocked.count());
                assert!(blocked.cells().all(|(x, y)| blocked.at(x, y) == Some(true)));
                let named: Vec<(usize, usize)> = blocked.cells().collect();
                let agreement = blocked.agree_with(named);
                assert!(agreement.is_identity());
            }
            Err(_) => refused += 1,
        }
        // A declared side is bounded before anything is read.
        let _ = GdMainLane::with_side(rng.below(100_000), vec![0u8; rng.below(64)]);
        // The unit-record reference reads a header and a fixed stride, so it is a second
        // parser of untrusted bytes and is fuzzed with the same payloads.
        let _ = sf_save::gd::unit_record_count(&probe);
        let _ = sf_save::gd::unit_record_cell(&probe, 0);
        let _ = sf_save::gd::unit_record_cells(&probe);
        let _ = sf_save::gd::unit_record_handle(&probe, 0);
        let _ = sf_save::gd::unit_record_unit_id(&probe, 0);
        let _ = sf_save::gd::unit_record_unit_id(&probe, probe.len());
        let _ = sf_save::gd::unit_record_lane_marker(&probe, 0);
        let _ = sf_save::gd::unit_record_lane_marker(&probe, probe.len());
        let _ = sf_save::gd::unit_record_lane_marks(&probe, 0);
        let _ = sf_save::gd::unit_record_lane_marks(&probe, probe.len());
        // The residual over the same random bytes: it must never panic, and its own two
        // halves must add up whenever the stream closes.
        if let Ok(lane) = GdMainLane::from_payload(probe.clone()) {
            if let Some(residual) = lane.figure_residual(&probe) {
                assert_eq!(residual.marked + residual.unmarked, residual.records);
                assert_eq!(
                    residual.unmarked,
                    residual.on_building_field + residual.unit_id_never_marked - residual.both
                        + residual.neither
                );
            }
        }
        // A synthetic stream that *does* close at the measured record size, over a random
        // lane, reaches the residual code itself.
        let count = rng.below(8);
        let mut stream = Vec::new();
        stream.extend_from_slice(&(count as u16).to_le_bytes());
        stream.extend_from_slice(&(count as u32).to_le_bytes());
        for _ in 0..count {
            let mut record = vec![0u8; 604];
            for slot in record.iter_mut() {
                *slot = rng.byte();
            }
            stream.extend_from_slice(&record);
        }
        let mut lane_bytes = Vec::new();
        for _ in 0..16 {
            lane_bytes.extend_from_slice(&rng.below(0x1_0000).to_le_bytes());
            lane_bytes.extend_from_slice(&0u16.to_le_bytes());
            lane_bytes.push(rng.byte());
        }
        if let Ok(lane) = GdMainLane::from_payload(lane_bytes) {
            let residual = lane
                .figure_residual(&stream)
                .expect("a synthetic stream closes at 604 B per record");
            assert_eq!(residual.records, count);
            assert_eq!(residual.marked + residual.unmarked, count);
            assert_eq!(
                residual.unmarked,
                residual.on_building_field + residual.unit_id_never_marked - residual.both
                    + residual.neither
            );
            assert!(residual.unmarked_share().is_some());
            assert_eq!(
                residual.named_union(),
                residual.on_building_field + residual.unit_id_never_marked - residual.both
            );
        }
    }
    println!("gd lane fuzz: {accepted} accepted, {refused} refused");
    assert!(
        refused > 0,
        "no random length was refused: the fuzz is not reaching the parser"
    );

    // Positive control: the shortest legal lane (1 × 1 × 5) is accepted, so the refusals
    // above are not a parser that refuses everything.
    assert!(GdMainLane::from_payload(vec![0u8; 5]).is_ok());
}

// ---------------------------------------------------------------------------
// 7. the item lane census (descriptive, asserts no meaning)
// ---------------------------------------------------------------------------

#[test]
fn item_lane_census_is_descriptive_only() {
    let image = Image::char_save(0xA1, 64);
    let save = image.parse();
    let cs = save.char_save().unwrap();
    let lanes = cs.lane_census().expect("records present");
    assert_eq!(lanes[0].min, 0x1A01);
    assert_eq!(
        lanes[0].max, 0x1A01,
        "lane 0 is constant in this synthetic image"
    );
    assert_eq!(lanes[0].distinct, 1);
    assert_eq!(lanes[1].distinct, 64, "lane 1 varies per record");
    assert_eq!(lanes[4].most_common, 0x5B00);
    // A record's lanes are values, not meanings.
    let rec = RawRecord::parse(&cs.items[0].bytes).unwrap();
    assert_eq!(rec.lanes()[0], 0x1A01);
    assert!(rec.lane(5).is_none(), "only five lanes exist");
    assert_eq!(item_lane_census_of(&save).len(), ITEM_WORDS);
}

fn item_lane_census_of(save: &SaveFile) -> Vec<u16> {
    save.char_save()
        .map(|cs| {
            cs.lane_census()
                .map(|l| l.iter().map(|s| s.most_common).collect())
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 8. the residual field: the item-id lane
// ---------------------------------------------------------------------------

#[test]
fn the_item_id_lane_is_bytes_4_to_6_and_zero_is_the_empty_marker() {
    // A record built from the measured shape the retail corpus shows:
    // `{u16 0x1A01, u16 slot, u16 itemId, u16 1, u16 0x5B00}`.
    let mut rec = [0u8; ITEM_RECORD_BYTES];
    rec[0..2].copy_from_slice(&0x1A01u16.to_le_bytes());
    rec[2..4].copy_from_slice(&7u16.to_le_bytes());
    rec[4..6].copy_from_slice(&4432u16.to_le_bytes());
    rec[6..8].copy_from_slice(&1u16.to_le_bytes());
    rec[8..10].copy_from_slice(&0x5B00u16.to_le_bytes());

    assert_eq!(ITEM_ID_LANE, 2, "the decoded lane is the third u16");
    assert_eq!(ITEM_ID_OFFSET, 4, "i.e. record bytes 4..6");

    let record = RawRecord::parse(&rec).unwrap();
    assert_eq!(record.item_id_raw(), 4432);
    assert_eq!(record.item_id(), Some(4432));
    assert_eq!(record.lane(ITEM_ID_LANE), Some(4432));
    // The other lanes are still lanes: no meaning is asserted for them by this test.
    assert_eq!(record.lane(0), Some(0x1A01));
    assert_eq!(record.lane(4), Some(0x5B00));

    // The empty marker: `0` is not a shipped item id, so it reads as "no item".
    let mut empty = rec;
    empty[4..6].copy_from_slice(&0u16.to_le_bytes());
    let record = RawRecord::parse(&empty).unwrap();
    assert_eq!(record.item_id(), None);
    assert_eq!(record.item_id_raw(), 0);
}

#[test]
fn char_save_exposes_the_item_ids_and_the_empty_slots() {
    let save = Image::char_save(0xA1, 4).parse();
    let cs = save.char_save().unwrap();
    // The synthetic records carry `01 1a | slot | 50 11 | 01 00 | 00 5b`, so lane 2 is the
    // per-record item id (0x1150 in this image) and none of them is the empty marker.
    assert_eq!(cs.item_ids().len(), 4);
    assert_eq!(
        cs.item_ids(),
        vec![0x1150; 4],
        "the synthetic lane 2 is constant"
    );
    assert_eq!(cs.empty_item_slots(), 0);
    // The decoded accessor reads the same lane the raw accessor does.
    for record in &cs.items {
        assert_eq!(record.item_id_raw(), record.lane(ITEM_ID_LANE).unwrap_or(0));
    }
}

// ---------------------------------------------------------------------------
// 9. fuzz: every count/size word at its boundary (no panic, no count-driven allocation)
// ---------------------------------------------------------------------------

/// A char payload whose item-count word is `count`, with `records` real records after it.
fn payload_with_count(count: u32, records: usize) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&wstr(&units("MicRaving")));
    payload.extend_from_slice(&wstr(&path_units("C:\\x.sav")));
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend_from_slice(&0u16.to_le_bytes());
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(&Image::hero_block());
    payload.extend_from_slice(&count.to_le_bytes());
    payload.extend_from_slice(&vec![0u8; records * ITEM_RECORD_BYTES]);
    payload
}

#[test]
fn fuzz_bounded_counts_never_panic_and_never_allocate_from_the_count_alone() {
    // Every count word the char parser reads from input, driven to its boundaries. The
    // contract (`AGENTS.md`, rule "No panics on input"): a named `Result`, never a panic, and never an allocation
    // whose size comes from the count word alone — the record loop allocates at most
    // `min(count, 4096)` and then reads each record out of the payload that must already
    // hold it.
    let records = 4usize;
    let cases: &[(u32, bool)] = &[
        (0, true),
        (1, true),
        (records as u32, true),
        (records as u32 + 1, false),
        (1_000, false),
        // Exactly at the ceiling: allowed by the `>` test, then refused for shortfall.
        (MAX_ITEM_RECORDS, false),
        // Above the ceiling: refused by the ceiling, before any shortfall arithmetic.
        (MAX_ITEM_RECORDS + 1, false),
        (u32::MAX, false),
    ];
    for (count, should_parse) in cases {
        let payload = payload_with_count(*count, records);
        let bytes = Image::container(0xA1, &[(0x0000_1B59, 8, &payload)]);
        match SaveFile::parse(&bytes) {
            Ok(save) => {
                assert!(
                    *should_parse,
                    "count {count} was accepted but should be refused"
                );
                assert_eq!(save.item_count(), Some(*count as usize));
            }
            Err(e) => {
                assert!(
                    !*should_parse,
                    "count {count} should parse but was refused: {e}"
                );
                let text = e.to_string();
                assert!(
                    text.contains("item record")
                        || text.contains("ceiling")
                        || text.contains("bytes follow"),
                    "the refusal must name the count problem: {text}"
                );
            }
        }
    }

    // The ceiling is enforced by the ceiling, not by the shortfall: a count above it is a
    // `Limit` refusal whatever the payload length.
    let payload = payload_with_count(MAX_ITEM_RECORDS + 1, records);
    let bytes = Image::container(0xA1, &[(0x0000_1B59, 8, &payload)]);
    let err = SaveFile::parse(&bytes).unwrap_err();
    assert!(err.to_string().contains("ceiling"), "{err}");
}

#[test]
fn fuzz_a_saved_string_count_at_its_boundary_is_refused_not_allocated() {
    // The `wstr` count word is the other input-driven length. `WStr::read` multiplies it by
    // two with a checked multiply and then asks the cursor for that many bytes, so an absurd
    // count is a cursor refusal, never a `Vec::with_capacity` of the count.
    use sf_io::bytes::Cursor;
    for count in [5u32, 0x0001_0000, 0x4000_0000, u32::MAX] {
        // Four units are present; every count above four must be refused by the cursor.
        let mut raw = count.to_le_bytes().to_vec();
        raw.extend_from_slice(&[0u8; 8]);
        let mut cursor = Cursor::new(&raw);
        let err = sf_save::wstr::WStr::read(&mut cursor).unwrap_err();
        assert!(
            err.to_string().contains("need") && err.to_string().contains("remaining"),
            "count {count}: the refusal names the shortfall: {err}"
        );
    }
    // And through the save parser, an absurd name count is the same refusal, not a panic.
    let mut payload = u32::MAX.to_le_bytes().to_vec();
    payload.extend_from_slice(&[0u8; 8]);
    let bytes = Image::container(0xA1, &[(0x0000_1B59, 8, &payload)]);
    let err = SaveFile::parse(&bytes).unwrap_err();
    assert!(
        err.to_string().contains("hero payload") || err.to_string().contains("need"),
        "{err}"
    );
}

// ---------------------------------------------------------------------------
// the display export (`0x2F`) and the GD main lane (`0x1A` slot 0)
// ---------------------------------------------------------------------------

#[test]
fn a_display_export_is_bgr_in_memory_and_rgb_by_pixel() {
    use sf_save::display_export::DisplayExport;

    // One pixel, stored as Blue=10, Green=20, Red=30.
    let block = [10u8, 20, 30];
    let export = DisplayExport::new(1, 1, &block).expect("a 1x1x3 view");
    assert_eq!(export.pixel(0, 0), Some([30, 20, 10]), "pixel() is R,G,B");
    assert_eq!(export.blue(0, 0), Some(10), "lane 0 is Blue");
    assert_eq!(export.green(0, 0), Some(20), "lane 1 is Green");
    assert_eq!(export.red(0, 0), Some(30), "lane 2 is Red");
    assert_eq!(export.lane(0, 0, 3), None, "there is no fourth lane");

    // Row-major, not column-major: in a 2x1 image the second pixel starts at byte 3.
    let two = [1u8, 2, 3, 4, 5, 6];
    let wide = DisplayExport::new(2, 1, &two).expect("a 2x1x3 view");
    assert_eq!(wide.pixel(1, 0), Some([6, 5, 4]));
    assert_eq!(wide.pixel(0, 1), None, "a 2x1 image has no second row");

    // Negative controls: a short block is refused, not zero-padded; a lane index outside
    // 0..3 is refused, not wrapped.
    assert_eq!(DisplayExport::new(1, 1, &block[..2]), None);
    assert_eq!(DisplayExport::new(2, 2, &block), None);
}

#[test]
fn an_empty_display_export_is_a_save_that_captured_no_frame() {
    use sf_save::display_export::DisplayExport;

    let empty = DisplayExport::new(0, 0, &[]).expect("a 0x0 view closes");
    assert!(empty.is_empty());
    assert_eq!(empty.width(), 0);
    assert_eq!(empty.pixel(0, 0), None);
    // The element type is named: this file is a module of the package's one test binary (round
    // 23), whose other modules put `serde_json`'s `PartialEq<Value> for u8` in the same crate, so
    // a bare `&[]` no longer infers `u8`.
    assert_eq!(empty.bytes(), &[] as &[u8]);

    // Positive control for the size check: 0x0 with one byte is NOT a valid empty view, so
    // `is_empty` cannot be satisfied by a block that merely got truncated.
    assert_eq!(DisplayExport::new(0, 0, &[0u8]), None);
    assert_eq!(DisplayExport::new(1, 1, &[]), None);
    assert_eq!(DisplayExport::new(0, 1, &[0u8, 0, 0]), None);
}

#[test]
fn the_map_info_display_export_is_the_block_it_copies() {
    use sf_save::mapinfo::GD_STATE_BYTES;

    let image = Image::map_save();
    let save = SaveFile::parse(&image.bytes).expect("the synthetic map save parses");
    let export = save.display_export().expect("a map save has an export");
    assert_eq!((export.width(), export.height()), (128, 128));
    assert_eq!(export.bytes().len(), GD_STATE_BYTES);
    assert_eq!(
        export.bytes(),
        save.gd_state_view().expect("the raw view").as_slice(),
        "the typed view does not reinterpret the block"
    );

    // The synthetic block is `byte i = i % 251`, so pixel (5, 7) is the triple at
    // (7 * 128 + 5) * 3 and `pixel()` reverses the three stored lanes.
    let at = (7 * 128 + 5) * 3;
    let raw = save.gd_state_view().expect("the raw view");
    assert_eq!(
        export.pixel(5, 7),
        Some([raw[at + 2], raw[at + 1], raw[at]])
    );
    // Negative control: the per-lane accessors agree with the same offsets, so a view that
    // swapped lanes would fail one of the two assertions above.
    assert_eq!(export.blue(5, 7), Some(raw[at]));
}

#[test]
fn an_equipment_edit_leaves_the_display_export_byte_identical() {
    use sf_save::mapinfo::EquipmentEdit;

    let image = Image::map_save();
    let save = SaveFile::parse(&image.bytes).expect("the synthetic map save parses");
    let before = save.display_export().expect("an export").bytes().to_vec();

    let written = save
        .write_with_equipment_item(&EquipmentEdit {
            slot: 5,
            item_id: 4501,
        })
        .expect("the equipment write");
    let after = SaveFile::parse(&written).expect("the written save re-parses");

    // Positive control: the edit did happen.
    let info = after.map_info().expect("save-info");
    assert_eq!(info.equipment_slot(5), Some(4501));
    // The block is not state: nothing derives it, so an unrelated edit cannot move it.
    assert_eq!(
        after.display_export().expect("an export").bytes(),
        before.as_slice(),
        "the display export is copied verbatim, never re-rendered"
    );
}

#[test]
fn the_six_named_flag_bits_are_single_bits_and_the_mask_they_union_to() {
    use sf_save::gd::flag;

    // The bits the six `CGdWorld.GetFlag*` accessors shift out, in the order the module
    // documents them (`0x00679080`, `0x00679020`, `0x006790E0`, `0x00679170`, `0x006791A0`,
    // `0x00679140`).
    assert_eq!(flag::BUILDING_FIELD, 0x0002);
    assert_eq!(flag::BLOCKED, 0x0004);
    assert_eq!(flag::FIGURE, 0x0010);
    assert_eq!(flag::WATER, 0x0040);
    assert_eq!(flag::WORK, 0x0100);
    assert_eq!(flag::SHORE, 0x0800);
    assert_eq!(flag::NAMED, 0x0956);

    // Negative controls: every constant is one bit (a constant that was a mask of two bits
    // would collide with its neighbour), and no constant is zero (a zero mask would make
    // `has_flags` meaningless).
    for mask in [
        flag::BUILDING_FIELD,
        flag::BLOCKED,
        flag::FIGURE,
        flag::WATER,
        flag::WORK,
        flag::SHORE,
    ] {
        assert_ne!(mask, 0);
        assert_eq!(mask.count_ones(), 1, "0x{mask:04x} is not a single bit");
    }
    // The two unnamed, corpus-present bits are outside the named mask.
    assert_eq!(flag::NAMED & (flag::UNNAMED_EDGE | flag::UNNAMED_RUN), 0);
    assert_eq!(flag::RECORDED, 0x0F56);
}

#[test]
fn a_gd_main_record_is_flag_bits_sector_and_path_bits() {
    use sf_save::gd::{self, GdMainRecord};

    let record = GdMainRecord::from_bytes(&[0x04, 0x00, 0x34, 0x12, 0xFF]).expect("five bytes");
    assert_eq!(record.flag_bits(), 0x0004);
    assert_eq!(record.sector(), 0x1234);
    assert_eq!(record.path_bits(), 0xFF);
    assert!(record.has_flags(gd::flag::BLOCKED));
    assert!(record.has_any_flag(gd::flag::BLOCKED | gd::flag::WATER));

    // Negative controls: the other named bits are clear, a zero mask is never "set", and a
    // four- or six-byte slice is refused rather than padded or truncated.
    assert!(!record.has_any_flag(gd::flag::WATER));
    assert!(!record.has_flags(gd::flag::BLOCKED | gd::flag::WATER));
    assert!(!record.has_flags(0));
    assert_eq!(GdMainRecord::from_bytes(&[0u8; 4]), None);
    assert_eq!(GdMainRecord::from_bytes(&[0u8; 6]), None);
}

#[test]
fn a_gd_main_lane_closes_only_on_a_square_grid_of_five_byte_records() {
    use sf_save::gd::GdMainLane;

    // Positive control: two cells are 20 bytes and side 2.
    let lane = GdMainLane::from_payload(vec![0u8; 20]).expect("2x2x5 closes");
    assert_eq!((lane.side(), lane.cells()), (2, 4));

    // Negative controls: a partial record, and a record count that is not a square.
    assert!(GdMainLane::from_payload(vec![0u8; 21]).is_err());
    assert!(GdMainLane::from_payload(vec![0u8; 15]).is_err());
    assert!(GdMainLane::from_payload(vec![0u8; 205]).is_err());
    // A declared side that disagrees with the payload is refused by name.
    let err = GdMainLane::with_side(3, vec![0u8; 20]).unwrap_err();
    assert!(err.to_string().contains("3×3"), "{err}");
}

#[test]
fn a_gd_main_lane_reaches_its_cells_in_row_major_order() {
    use sf_save::gd::{self, GdMainLane};

    // 2x2 cells: (0,0) blocked, (0,1) water, (1,0) figure, (1,1) nothing.
    let mut bytes = Vec::new();
    for flags in [gd::flag::BLOCKED, gd::flag::FIGURE, gd::flag::WATER, 0] {
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(&7u16.to_le_bytes());
        bytes.push(0);
    }
    let lane = GdMainLane::from_payload(bytes).expect("2x2x5 closes");

    assert_eq!(
        lane.record(0, 0).map(|r| r.flag_bits()),
        Some(gd::flag::BLOCKED)
    );
    assert_eq!(
        lane.record(0, 1).map(|r| r.flag_bits()),
        Some(gd::flag::WATER),
        "the second row starts at cell index side"
    );
    assert_eq!(
        lane.record(1, 0).map(|r| r.flag_bits()),
        Some(gd::flag::FIGURE)
    );
    assert_eq!(lane.record(2, 0), None);
    assert_eq!(lane.record(0, 2), None);
    assert_eq!(lane.cells_with_flags(gd::flag::BLOCKED), 1);
    assert_eq!(
        lane.cells_with_any_flag(gd::flag::WATER | gd::flag::FIGURE),
        2
    );
    assert_eq!(lane.max_sector(), Some(7));
}

#[test]
fn a_map_save_exposes_the_gd_main_lane_from_its_nested_container() {
    use sf_save::gd::{self, GD_MAIN_RECORD_BYTES};

    // 2x2 lane, one cell with the shore bit, inside a slot-1 `0x24` container.
    let mut lane_bytes = Vec::new();
    for flags in [gd::flag::SHORE, 0, 0, 0] {
        lane_bytes.extend_from_slice(&flags.to_le_bytes());
        lane_bytes.extend_from_slice(&0u16.to_le_bytes());
        lane_bytes.push(0);
    }
    assert_eq!(lane_bytes.len(), 4 * GD_MAIN_RECORD_BYTES);

    let image = Image::map_save_with_gd_lane(&lane_bytes);
    let save = SaveFile::parse(&image.bytes).expect("the synthetic map save parses");
    let lanes = save.gd_main_lanes();
    assert_eq!(lanes.len(), 1, "one `0x1A` slot-0 lane in the file");
    assert_eq!(lanes[0].side(), 2);
    assert!(lanes[0]
        .record(0, 0)
        .expect("cell 0,0")
        .has_flags(gd::flag::SHORE));

    // Negative control: the same file with the chunk id moved off slot 0 exposes no lane,
    // so the slot filter is doing the work rather than the container being found anyway.
    let no_slot0 = Image::map_save_with_gd_lane_at(0x0001_001A, &lane_bytes);
    let save = SaveFile::parse(&no_slot0.bytes).expect("parses");
    assert!(save.gd_main_lanes().is_empty());
}

// ---------------------------------------------------------------------------
// 12. the `Figure` lane, and the unit-record stream it is measured against
// ---------------------------------------------------------------------------

/// A lane over a list of flag words, row-major, as a `GdMainLane`.
fn lane_from_flags(flags: &[u16]) -> sf_save::gd::GdMainLane {
    let mut bytes = Vec::new();
    for word in flags {
        bytes.extend_from_slice(&word.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.push(0);
    }
    sf_save::gd::GdMainLane::from_payload(bytes).expect("a square lane of five-byte records")
}

#[test]
fn a_figure_cell_view_reads_only_the_figure_bit() {
    use sf_save::gd::{self, GdMainLane};

    // 2x2, row-major: (0,0) Figure, (1,0) bit 5, (0,1) bit 7, (1,1) Blocked.
    let lane = lane_from_flags(&[
        gd::flag::FIGURE,
        gd::flag::UNNAMED_EDGE,
        0x0080,
        gd::flag::BLOCKED,
    ]);
    let figures = lane.figure_cells();

    assert_eq!(figures.side(), 2);
    assert_eq!(figures.at(0, 0), Some(true));
    assert_eq!(figures.at(1, 0), Some(false), "bit 5 is not the Figure bit");
    assert_eq!(figures.at(0, 1), Some(false), "bit 7 is not the Figure bit");
    assert_eq!(
        figures.at(1, 1),
        Some(false),
        "Blocked is not the Figure bit"
    );
    assert_eq!(
        figures.at(2, 0),
        None,
        "outside the grid is None, not false"
    );
    assert_eq!(figures.at(0, 2), None);
    assert_eq!(figures.count(), 1);
    assert_eq!(figures.cells().collect::<Vec<_>>(), vec![(0, 0)]);

    // Negative control: move the one bit that was set to its neighbour and the view sees
    // nothing — a planted wrong bit cannot be read as a figure.
    let planted = lane_from_flags(&[gd::flag::UNNAMED_EDGE, 0x0080, 0, gd::flag::BLOCKED]);
    assert_eq!(planted.figure_cells().count(), 0);
    assert!(planted.figure_cells().cells().next().is_none());

    // The empty lane: no cells, no division by a zero side, and no figure.
    let empty = GdMainLane::from_payload(Vec::new()).expect("a 0x0 lane closes at zero bytes");
    assert_eq!(empty.side(), 0);
    assert_eq!(empty.figure_cells().count(), 0);
    assert!(empty.figure_cells().cells().next().is_none());
    assert_eq!(empty.figure_cells().at(0, 0), None);
}

#[test]
fn a_figure_agreement_names_both_sides_of_a_disagreement() {
    use sf_save::gd;

    // 3x3 with one figure at (1,1).
    let mut flags = vec![0u16; 9];
    flags[4] = gd::flag::FIGURE;
    let lane = lane_from_flags(&flags);
    let figures = lane.figure_cells();

    // A duplicate cell is one cell (the lane has one bit per cell) and an out-of-grid cell
    // is dropped, not counted as a miss.
    let agreement = figures.agree_with([(1, 1), (2, 2), (1, 1), (9, 9)]);
    assert_eq!(agreement.lane_cells, 1);
    assert_eq!(agreement.known_cells, 2);
    assert_eq!(agreement.shared, 1);
    assert_eq!(agreement.lane_only(), 0);
    assert_eq!(agreement.known_only(), 1);
    assert_eq!(agreement.lane_precision(), Some(1.0));
    assert_eq!(agreement.known_recall(), Some(0.5));
    assert!(!agreement.is_identity());

    // Negative control: the same lane with the bit one cell to the left agrees with nothing,
    // and the measurement says so instead of rounding a near miss up.
    let mut shifted = vec![0u16; 9];
    shifted[3] = gd::flag::FIGURE;
    let moved = lane_from_flags(&shifted)
        .figure_cells()
        .agree_with([(1, 1), (2, 2)]);
    assert_eq!(
        (moved.shared, moved.known_only(), moved.lane_only()),
        (0, 2, 1)
    );
    assert_eq!(moved.known_recall(), Some(0.0));

    // Identity: the lane and the known set are the same set.
    let same = figures.agree_with([(1, 1)]);
    assert!(same.is_identity());
    assert_eq!(same.lane_precision(), Some(1.0));
    assert_eq!(same.known_recall(), Some(1.0));

    // An empty lane has no precision to state — `0/0` must not read as a failure.
    let empty = sf_save::gd::GdMainLane::from_payload(Vec::new()).expect("0x0 closes");
    let none = empty.figure_cells().agree_with([(0, 0)]);
    assert_eq!(none.lane_precision(), None);
    assert_eq!(none.known_recall(), None);
}

/// A `0x0010` unit-record stream: `{u16 max_used, u32 count}` then `count` 604-byte records.
///
/// Each record is given as `(x, y, unit_id, lane_marker)`; the handle is `1` and every other
/// byte of the record is zero.
fn unit_stream(records: &[(u16, u16, u16, u16)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(records.len() as u16).to_le_bytes());
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    for (x, y, unit_id, marker) in records {
        let mut record = vec![0u8; 604];
        record[0..2].copy_from_slice(&1u16.to_le_bytes());
        record[2..4].copy_from_slice(&x.to_le_bytes());
        record[4..6].copy_from_slice(&y.to_le_bytes());
        record[40..42].copy_from_slice(&unit_id.to_le_bytes());
        record[498..500].copy_from_slice(&marker.to_le_bytes());
        out.extend_from_slice(&record);
    }
    out
}

#[test]
fn a_figure_residual_splits_the_records_the_lane_leaves_unmarked() {
    use sf_save::gd::{self, GdMainLane};

    // A 4x4 lane. (0,0) and (1,0) carry the `Figure` bit, (3,0) and (3,1) carry
    // `BuildingField`; the rest carry nothing.
    let mut flags = vec![0u16; 16];
    flags[0] = gd::flag::FIGURE;
    flags[1] = gd::flag::FIGURE;
    flags[3] = gd::flag::BUILDING_FIELD;
    flags[7] = gd::flag::BUILDING_FIELD;
    let lane = lane_from_flags(&flags);

    // Two records of type 3 are on marked cells; the rest are not.
    let stream = unit_stream(&[
        (0, 0, 3, 42),  // marked
        (1, 0, 3, 42),  // marked
        (2, 0, 7, 105), // unmarked, type 7 is never marked on this lane
        (3, 0, 3, 142), // unmarked, on a `BuildingField` cell, type 3 is marked
        (0, 1, 7, 124), // unmarked, type 7
        (1, 1, 9, 105), // unmarked, type 9
        (2, 1, 3, 41),  // unmarked, neither
        (3, 1, 7, 105), // unmarked, both
    ]);

    let residual = lane
        .figure_residual(&stream)
        .expect("the stream closes at 604 B per record");
    assert_eq!(residual.records, 8);
    assert_eq!(residual.marked, 2);
    assert_eq!(residual.unmarked, 6);
    assert_eq!(residual.on_building_field, 2);
    assert_eq!(residual.unit_id_never_marked, 4);
    assert_eq!(residual.both, 1);
    assert_eq!(residual.neither, 1);
    assert_eq!(residual.named_union(), 5);
    assert_eq!(residual.unmarked_share(), Some(0.75));

    // The lane marker word is read at `+498` and nowhere else. The record's `+36`
    // ("authoring token") and its `+40` (`UnitID`) are different words: a value planted
    // there must not come back as the marker.
    let mut planted = stream.clone();
    let at = 6 + 36;
    planted[at..at + 2].copy_from_slice(&0xffffu16.to_le_bytes());
    let at = 6 + 40;
    planted[at..at + 2].copy_from_slice(&0xffffu16.to_le_bytes());
    assert_eq!(sf_save::gd::unit_record_lane_marker(&planted, 0), Some(42));
    assert_eq!(sf_save::gd::unit_record_unit_id(&planted, 0), Some(0xffff));

    // The prediction: the five measured values mean "not marked", every other value means
    // "marked". It is a prediction, and the reader reports the word as stored.
    assert_eq!(sf_save::gd::unit_record_lane_marker(&stream, 2), Some(105));
    assert_eq!(sf_save::gd::unit_record_lane_marks(&stream, 2), Some(false));
    assert_eq!(sf_save::gd::unit_record_lane_marks(&stream, 0), Some(true));
    assert_eq!(sf_save::gd::unit_record_lane_marks(&stream, 99), None);

    // Negative control with teeth: a lane whose `Figure` bit sits on the *wrong* cells
    // reports a different residual — the reader reads the lane, not a constant. The two
    // cells carry the bit, but no record stands on them.
    let mut shifted = flags.clone();
    shifted[0] = 0;
    shifted[1] = 0;
    shifted[8] = gd::flag::FIGURE;
    shifted[9] = gd::flag::FIGURE;
    let other = lane_from_flags(&shifted);
    let other_residual = other
        .figure_residual(&stream)
        .expect("the stream closes at 604 B per record");
    assert_eq!(other_residual.marked, 0);
    assert_eq!(other_residual.unmarked, 8);
    assert_eq!(other_residual.on_building_field, 2);
    assert_eq!(other_residual.unit_id_never_marked, 8);
    assert_eq!(other_residual.both, 2);
    assert_eq!(other_residual.neither, 0);

    // A stream that does not close at the measured record size is refused, not guessed at.
    let mut short = stream.clone();
    short.pop();
    assert!(lane.figure_residual(&short).is_none());
    assert!(sf_save::gd::unit_record_lane_marker(&short, 0).is_none());

    // An empty stream is a different thing from an unreadable one: no rate to state.
    let empty = unit_stream(&[]);
    let empty_residual = lane
        .figure_residual(&empty)
        .expect("an empty stream closes");
    assert_eq!(empty_residual.records, 0);
    assert_eq!(empty_residual.unmarked_share(), None);
    assert_eq!(empty_residual.named_union(), 0);

    // A lane of no cells is safe.
    let no_cells = GdMainLane::from_payload(Vec::new()).expect("a 0x0 lane closes at zero bytes");
    let none = no_cells
        .figure_residual(&stream)
        .expect("the stream closes at 604 B per record");
    assert_eq!(none.marked, 0);
    assert_eq!(none.unmarked, 8);
}

#[test]
fn a_blocked_cell_view_reads_only_the_blocked_bit() {
    use sf_save::gd::{self, GdMainLane};

    // 2x2, row-major: (0,0) Blocked, (1,0) BuildingField, (0,1) Water, (1,1) Figure.
    let lane = lane_from_flags(&[
        gd::flag::BLOCKED,
        gd::flag::BUILDING_FIELD,
        gd::flag::WATER,
        gd::flag::FIGURE,
    ]);
    let blocked = lane.blocked_cells();

    assert_eq!(blocked.side(), 2);
    assert_eq!(blocked.at(0, 0), Some(true));
    assert_eq!(
        blocked.at(1, 0),
        Some(false),
        "BuildingField is not the Blocked bit"
    );
    assert_eq!(blocked.at(0, 1), Some(false), "Water alone is not Blocked");
    assert_eq!(blocked.at(1, 1), Some(false), "Figure is not Blocked");
    assert_eq!(
        blocked.at(2, 0),
        None,
        "outside the grid is None, not false"
    );
    assert_eq!(blocked.count(), 1);
    assert_eq!(blocked.cells().collect::<Vec<_>>(), vec![(0, 0)]);

    // A cell carrying Blocked *with* other bits is still blocked: the view reads the bit, not
    // the whole word.
    let mixed = lane_from_flags(&[gd::flag::BLOCKED | gd::flag::WATER | 0x0200, 0, 0, 0]);
    assert_eq!(mixed.blocked_cells().at(0, 0), Some(true));

    // Negative control: plant a set bit at every *neighbouring* bit instead of bit 2 and the
    // view must see nothing. Bit 1 (BuildingField), 3, 7 and 9 all occur in the corpus, so a
    // reader that shifted by one would pass a sloppier test.
    for wrong in [0x0002u16, 0x0008, 0x0080, 0x0200, 0x1000, 0x2000] {
        let planted = lane_from_flags(&[wrong, wrong, wrong, wrong]);
        assert_eq!(
            planted.blocked_cells().count(),
            0,
            "0x{wrong:04x} is not the Blocked bit"
        );
        assert!(planted.blocked_cells().cells().next().is_none());
    }

    // The agreement counts both sides of a disagreement and drops duplicates.
    let agreement = lane
        .blocked_cells()
        .agree_with([(0, 0), (0, 0), (1, 1), (9, 9)]);
    assert_eq!(
        (
            agreement.lane_cells,
            agreement.known_cells,
            agreement.shared
        ),
        (1, 2, 1)
    );
    assert_eq!(agreement.known_recall(), Some(0.5));
    assert!(!agreement.is_identity());

    // The empty lane: no cells, no division by a zero side, and no blocked cell.
    let empty = GdMainLane::from_payload(Vec::new()).expect("a 0x0 lane closes at zero bytes");
    assert_eq!(empty.side(), 0);
    assert_eq!(empty.blocked_cells().count(), 0);
    assert_eq!(empty.blocked_cells().at(0, 0), None);
    assert_eq!(
        empty.blocked_cells().agree_with([(0, 0)]).lane_precision(),
        None
    );
}

#[test]
fn a_unit_record_stream_declares_its_count_and_its_cells_only_when_it_closes() {
    use sf_save::gd::{unit_record_cell, unit_record_cells, unit_record_count};

    let payload = Image::unit_payload(&[(3, 4), (5, 6)]);
    assert_eq!(unit_record_count(&payload), Some(2));
    assert_eq!(unit_record_cell(&payload, 0), Some((3, 4)));
    assert_eq!(unit_record_cell(&payload, 1), Some((5, 6)));
    assert_eq!(
        unit_record_cell(&payload, 2),
        None,
        "past the declared count"
    );
    assert_eq!(unit_record_cells(&payload), Some(vec![(3, 4), (5, 6)]));

    // Negative controls: a header that is not six bytes declares nothing; a stream whose
    // length is not `header + count x 604` is refused rather than read at a guessed stride;
    // and a count that disagrees with the length is refused even for record 0.
    assert_eq!(unit_record_count(&[0u8; 5]), None);
    assert_eq!(unit_record_cells(&[0u8; 5]), None);
    let mut short = payload.clone();
    short.pop();
    assert_eq!(
        unit_record_count(&short),
        Some(2),
        "the header still decodes"
    );
    assert_eq!(
        unit_record_cell(&short, 0),
        None,
        "but the record size does not"
    );
    assert_eq!(unit_record_cells(&short), None);
    let mut overcounted = payload.clone();
    overcounted[2..6].copy_from_slice(&3u32.to_le_bytes());
    assert_eq!(unit_record_count(&overcounted), Some(3));
    assert_eq!(unit_record_cells(&overcounted), None);
}

#[test]
fn a_unit_record_names_its_handle_at_plus_0_and_its_unit_id_at_plus_40() {
    use sf_save::gd::{
        unit_record_cell, unit_record_count, unit_record_handle, unit_record_unit_id,
    };

    let payload = Image::unit_payload_with(&[(7, (3, 4), 352), (9, (5, 6), 1853)]);
    assert_eq!(unit_record_count(&payload), Some(2));
    assert_eq!(unit_record_handle(&payload, 0), Some(7));
    assert_eq!(unit_record_handle(&payload, 1), Some(9));
    assert_eq!(unit_record_unit_id(&payload, 0), Some(352));
    assert_eq!(unit_record_unit_id(&payload, 1), Some(1853));
    assert_eq!(unit_record_cell(&payload, 1), Some((5, 6)));
    assert_eq!(
        unit_record_handle(&payload, 2),
        None,
        "past the declared count"
    );
    assert_eq!(unit_record_unit_id(&payload, 2), None);

    // Negative control: the words are read at their measured offsets, not their neighbours.
    // A distinct value planted at `+38` is not the unit id, and one planted at the cell's
    // `x` (`+2`) is not the handle.
    let mut moved = payload.clone();
    moved[6 + 38..6 + 40].copy_from_slice(&0x1234u16.to_le_bytes());
    moved[6 + 2..6 + 4].copy_from_slice(&0x0011u16.to_le_bytes());
    assert_eq!(
        unit_record_unit_id(&moved, 0),
        Some(352),
        "the id is at +40"
    );
    assert_eq!(
        unit_record_handle(&moved, 0),
        Some(7),
        "the handle is at +0"
    );
    assert_eq!(unit_record_cell(&moved, 0), Some((0x0011, 4)));

    // A stream whose length is not `header + count x 604` is refused, not read at a guess.
    let mut short = payload.clone();
    short.pop();
    assert_eq!(unit_record_handle(&short, 0), None);
    assert_eq!(unit_record_unit_id(&short, 0), None);

    // A stored zero id is reported as stored: it is not a `Units` row, and dropping it to
    // `None` would make "no id recorded" and "the row the map calls 0" the same answer.
    let zero = Image::unit_payload_with(&[(1, (0, 0), 0)]);
    assert_eq!(unit_record_unit_id(&zero, 0), Some(0));
    assert_eq!(unit_record_handle(&zero, 0), Some(1));
}

#[test]
fn a_unit_record_handle_is_bounded_by_the_max_used_word_the_save_declares() {
    use sf_save::gd::unit_record_handle;

    // `max_used` is the header's first u16 (the value the engine's `GetMaxUsed` reads).
    let mut payload =
        Image::unit_payload_with(&[(1, (0, 0), 10), (2, (1, 1), 11), (4, (2, 2), 12)]);
    payload[0..2].copy_from_slice(&7u16.to_le_bytes());
    let max_used = u16::from_le_bytes([payload[0], payload[1]]);

    // The check the corpus test applies, with its own negative control: a handle equal to
    // `max_used` is inside the array the loader indexes; `max_used + 1` is not.
    let inside = |handle: u16| handle >= 1 && handle <= max_used;
    let handles: Vec<u16> = (0..3)
        .filter_map(|i| unit_record_handle(&payload, i))
        .collect();
    assert_eq!(handles, vec![1, 2, 4]);
    assert!(handles.iter().all(|h| inside(*h)));
    assert!(
        !inside(max_used.saturating_add(1)),
        "the bound must reject a handle past max_used"
    );
}

#[test]
fn a_map_save_pairs_each_gd_lane_with_its_map_path_and_unit_records() {
    use sf_save::gd;

    // 2x2 lane with one figure at (1,0), two unit records at (0,0) and (1,0).
    let lane = lane_from_flags(&[0, gd::flag::FIGURE, 0, 0]);
    let units = Image::unit_payload(&[(0, 0), (1, 0)]);
    let image = Image::map_save_with_gd_parts(
        0x0000_001A,
        lane.bytes(),
        "map\\Campaign3\\P209_Kathai.map",
        &units,
    );
    let save = SaveFile::parse(&image.bytes).expect("the synthetic map save parses");
    let views = save.gd_map_views();
    // Both `0x24`-family containers are reported: slot 0 is the player DB (no lane) and
    // slot 1 is the per-map GD container. "No lane here" and "no container" stay distinct.
    assert_eq!(views.len(), 2);
    let view = views
        .iter()
        .find(|view| view.slot == 1)
        .expect("the slot-1 GD container is reported");
    assert_eq!(view.slot, 1);
    assert_eq!(
        view.map_path.as_deref(),
        Some("map\\Campaign3\\P209_Kathai.map")
    );
    let measured = view.lane.as_ref().expect("the lane closes");
    assert_eq!(measured.side(), 2);
    assert_eq!(view.unit_records, Some(2));
    assert_eq!(view.unit_record_cells, Some(vec![(0, 0), (1, 0)]));

    // The measurement the wave-W corpus test makes: the lane's Figure cell is one of the
    // unit-record cells, and the one record it does not mark is counted, not explained away.
    let agreement = measured
        .figure_cells()
        .agree_with(view.unit_record_cells.iter().flatten().copied());
    assert_eq!((agreement.lane_cells, agreement.known_cells), (1, 2));
    assert_eq!((agreement.shared, agreement.known_only()), (1, 1));

    // `gd_main_lanes` is the same lane set, so the new pairing did not change it.
    assert_eq!(save.gd_main_lanes().len(), 1);

    // Negative controls: moving the lane off slot 0 keeps the container and its count but
    // exposes no lane, so the slot filter is doing the work; and a 5-byte unit stream is
    // "no count", not "no figures" for the lane.
    let no_slot0 = Image::map_save_with_gd_parts(
        0x0001_001A,
        lane.bytes(),
        "map\\Campaign3\\P209_Kathai.map",
        &units,
    );
    let save = SaveFile::parse(&no_slot0.bytes).expect("parses");
    let views = save.gd_map_views();
    let gd = views
        .iter()
        .find(|view| view.slot == 1)
        .expect("the GD container is still reported");
    assert!(gd.lane.is_none());
    assert_eq!(gd.unit_records, Some(2));
    assert!(save.gd_main_lanes().is_empty());

    let no_count = Image::map_save_with_gd_parts(
        0x0000_001A,
        lane.bytes(),
        "map\\Campaign3\\P209_Kathai.map",
        &[0u8; 5],
    );
    let save = SaveFile::parse(&no_count.bytes).expect("parses");
    let views = save.gd_map_views();
    let gd = views
        .iter()
        .find(|view| view.slot == 1)
        .expect("the GD container is reported");
    assert_eq!(gd.unit_records, None);
    assert_eq!(gd.unit_record_cells, None);
    assert!(gd.lane.is_some(), "the lane does not depend on the count");
}
