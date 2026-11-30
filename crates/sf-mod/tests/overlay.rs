// SPDX-License-Identifier: GPL-3.0-or-later
//! T16.2 tests: composing a mod database over the base.
//!
//! Three kinds of test live here: **synthetic** CFF images the test authors (a base and a mod, so
//! every branch of the rule is exercised including the negative controls), the **measured loader
//! table** itself, and the **real** `dwarf_tower_dependency.cff` measured against the retail
//! `GameData.cff`, which skips when the corpus is absent.
//!
//! The pins in the real-corpus test moved once for this workpackage's second change: the overlay
//! now gates on the engine's mod-DB loader (`evidence/wave-w-16-merge.md`), so chunks 2012, 2025
//! and 2026 are ignored rather than composed. Every changed assertion carries that reason.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_data::Database;
use sf_mod::{
    identity_field, identity_key, overlay_database, IgnoredReason, KeyWidth, ModDatabase,
};
use std::path::PathBuf;

fn install_dir() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// A ChunkFile **v2** image — the schema `GameData.cff` uses (12-byte descriptors).
fn cff(chunks: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (id, version, payload) in chunks {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(payload);
    }
    out
}

/// A 76-byte `Spells` record whose `SpellID` (offset 0) is `id`.
fn spell(id: u16, marker: u8) -> Vec<u8> {
    let mut r = vec![marker; 76];
    r[0..2].copy_from_slice(&id.to_le_bytes());
    r
}

/// A 75-byte `SpellLines` record.
fn spell_line(id: u16, marker: u8) -> Vec<u8> {
    let mut r = vec![marker; 75];
    r[0..2].copy_from_slice(&id.to_le_bytes());
    r
}

/// A 5-byte `UnitEquipment` record whose `UnitID` is `unit`.
fn unit_equipment(unit: u16, marker: u8) -> Vec<u8> {
    let mut r = vec![marker; 5];
    r[0..2].copy_from_slice(&unit.to_le_bytes());
    r
}

/// A 4-byte `item_sets` record: `SetID` is a `u8` at offset 0, and the loader keys on it.
fn item_set(set: u8, marker: u8) -> Vec<u8> {
    vec![set, marker, 0, 0]
}

/// A 6-byte `merchant_items` record: `MerchantID u16`, `ItemID u16`, `Count u16`.
fn merchant_item(merchant: u16, item: u16) -> Vec<u8> {
    let mut r = vec![0u8; 6];
    r[0..2].copy_from_slice(&merchant.to_le_bytes());
    r[2..4].copy_from_slice(&item.to_le_bytes());
    r
}

/// A 17-byte `quests` record: `QuestID` is a `u32` at offset 0, and the loader keys on it.
fn quest(id: u32, marker: u8) -> Vec<u8> {
    let mut r = vec![marker; 17];
    r[0..4].copy_from_slice(&id.to_le_bytes());
    r
}

fn mod_db(label: &str, bytes: &[u8]) -> ModDatabase {
    ModDatabase {
        label: label.to_string(),
        database: Database::parse(bytes).expect("the synthetic mod parses"),
        bytes: bytes.len() as u64,
        hash: "0000000000000000".to_string(),
    }
}

#[test]
fn a_new_chunk_is_appended_whole() {
    let base = Database::parse(&cff(&[(2002, 3, spell(1, 0xAA))])).unwrap();
    let modded = mod_db("m", &cff(&[(2054, 5, spell_line(9, 0xBB))]));
    let report = overlay_database(&base, "base", &[modded]);
    assert_eq!(report.appended_chunks, 1);
    assert_eq!(report.merged_chunks, 2);
    assert_eq!(report.merged_records, 2);
    assert_eq!(report.replaced_records, 0);
    let touched = report.touched.iter().find(|d| d.id == 2054).unwrap();
    assert!(touched.appended_chunk);
    assert_eq!(touched.base_records, 0);
    assert_eq!(touched.identity.as_deref(), Some("SpellLineID"));
}

#[test]
fn a_matching_identity_replaces_and_a_new_one_appends() {
    let base = Database::parse(&cff(&[(
        2002,
        3,
        [spell(1, 0xAA), spell(2, 0xAA)].concat(),
    )]))
    .unwrap();
    let modded = mod_db(
        "m",
        &cff(&[(2002, 3, [spell(2, 0xBB), spell(3, 0xCC)].concat())]),
    );
    let report = overlay_database(&base, "base", &[modded]);
    assert_eq!(report.base_records, 2);
    assert_eq!(report.replaced_records, 1, "SpellID 2 exists in the base");
    assert_eq!(report.appended_records, 1, "SpellID 3 does not");
    assert_eq!(report.merged_records, 3);
    assert_eq!(report.appended_chunks, 0);

    // What the rule actually produced, not just its counts: key 2 carries the mod's bytes.
    let spells = report.merged.iter().find(|t| t.id == 2002).unwrap();
    assert_eq!(spells.records.len(), 3);
    let replaced = spells
        .records
        .iter()
        .find(|r| r.bytes.get(..2) == Some(2u16.to_le_bytes().as_slice()))
        .expect("SpellID 2 survives");
    assert_eq!(replaced.bytes.get(2), Some(&0xBB));
    assert_eq!(replaced.from_mod, Some(0));
    let base_only = spells
        .records
        .iter()
        .find(|r| r.bytes.get(..2) == Some(1u16.to_le_bytes().as_slice()))
        .expect("SpellID 1 is untouched");
    assert_eq!(base_only.bytes.get(2), Some(&0xAA));
    assert_eq!(base_only.from_mod, None);
    // And a mod whose records both match base keys replaces both and appends nothing.
    let same = mod_db(
        "m",
        &cff(&[(2002, 3, [spell(1, 0xAA), spell(2, 0xBB)].concat())]),
    );
    let same_report = overlay_database(&base, "base", &[same]);
    assert_eq!(same_report.appended_records, 0);
    assert_eq!(same_report.replaced_records, 2);
    assert_eq!(same_report.merged_records, 2);
}

#[test]
fn a_list_valued_chunk_appends_instead_of_replacing() {
    // One merchant has several `merchant_items` rows, so `MerchantID` is not an identity there.
    // 2042 is opened by the loader (0x07FA v1, 0x0064BE70), so this exercises rule 3 rather
    // than the engine gate (which once used 2025 — a chunk the loader never opens).
    let base = Database::parse(&cff(&[(
        2042,
        1,
        [merchant_item(5, 1), merchant_item(5, 2)].concat(),
    )]))
    .unwrap();
    let modded = mod_db("m", &cff(&[(2042, 1, merchant_item(5, 3))]));
    let report = overlay_database(&base, "base", &[modded]);
    assert_eq!(
        report.replaced_records, 0,
        "a repeated key is not an identity"
    );
    assert_eq!(report.appended_records, 1);
    assert_eq!(report.merged_records, 3);
    assert!(report.list_valued_chunks.contains(&2042));
    let table = report.merged.iter().find(|t| t.id == 2042).unwrap();
    assert!(!table.base_keys_unique);
    assert_eq!(table.records.len(), 3);
}

#[test]
fn a_u8_key_replaces() {
    // `item_sets` starts with a u8 `SetID`; the loader at 0x0064B810 inserts through a map whose
    // comparisons are byte-wide (0x0063F689). The rule therefore keys on the u8, not on nothing.
    let base = Database::parse(&cff(&[(
        2072,
        1,
        [item_set(1, 0x11), item_set(2, 0x22)].concat(),
    )]))
    .unwrap();
    let modded = mod_db("m", &cff(&[(2072, 1, item_set(2, 0x33))]));
    let report = overlay_database(&base, "base", &[modded]);
    assert_eq!(report.replaced_records, 1);
    assert_eq!(report.appended_records, 0);
    assert_eq!(report.merged_records, 2);
    let table = report.merged.iter().find(|t| t.id == 2072).unwrap();
    assert_eq!(table.identity_field, Some("SetID"));
    assert_eq!(identity_key(2072).map(|(_, w)| w), Some(KeyWidth::U8));
    assert_eq!(table.records[1].bytes, item_set(2, 0x33));
}

#[test]
fn a_u32_key_replaces() {
    // `quests` starts with a u32 `QuestID`; the loader at 0x0064CF90 inserts through a helper
    // that compares a full dword (0x0064CFAB region / 0x006402F0).
    let base = Database::parse(&cff(&[(
        2061,
        1,
        [quest(7, 0x11), quest(8, 0x22)].concat(),
    )]))
    .unwrap();
    let modded = mod_db("m", &cff(&[(2061, 1, quest(8, 0x33))]));
    let report = overlay_database(&base, "base", &[modded]);
    assert_eq!(report.replaced_records, 1);
    assert_eq!(report.appended_records, 0);
    assert_eq!(identity_key(2061).map(|(_, w)| w), Some(KeyWidth::U32));
    let table = report.merged.iter().find(|t| t.id == 2061).unwrap();
    assert_eq!(table.records[1].bytes, quest(8, 0x33));
}

#[test]
fn an_unknown_chunk_id_has_no_identity() {
    // Rule 4's branch stays reachable only for a chunk with a field map but no integer first
    // field; the shipped map has none, so the negative control is an id with no map at all.
    assert!(identity_key(9999).is_none());
    assert!(identity_field(9999).is_none());
}

#[test]
fn the_engine_gate_ignores_chunks_the_mod_loader_does_not_open() {
    // 2025 `unit_equipment` is not opened by 0x0064C230 (it is opened by 0x0066B470, which the
    // mod loader never calls), so a mod's records for it are not composed.
    let base = Database::parse(&cff(&[
        (2002, 3, spell(1, 0xAA)),
        (
            2025,
            1,
            [unit_equipment(5, 0x01), unit_equipment(5, 0x02)].concat(),
        ),
    ]))
    .unwrap();
    let modded = mod_db(
        "m",
        &cff(&[
            (2002, 3, spell(2, 0xBB)),
            (2025, 1, unit_equipment(5, 0x03)),
        ]),
    );
    let report = overlay_database(&base, "base", &[modded]);
    assert_eq!(
        report.merged_records, 4,
        "only the spell is composed: 1 base spell + 2 untouched base equipment + 1 mod spell"
    );
    assert_eq!(report.appended_records, 1);
    assert_eq!(report.ignored.len(), 1);
    assert_eq!(report.ignored[0].id, 2025);
    assert_eq!(report.ignored[0].reason, IgnoredReason::NotInTrain);
    assert_eq!(report.ignored[0].records, 1);
    assert_eq!(report.mods[0].ignored_chunks, 1);
    assert_eq!(report.mods[0].ignored_records, 1);
    let equipment = report.merged.iter().find(|t| t.id == 2025).unwrap();
    assert_eq!(equipment.records.len(), 2, "the base chunk is unchanged");

    // Negative control: the same record under an id the loader opens is composed, so it is the
    // gate — not the record — that refused the 2025 one.
    let control = mod_db("m", &cff(&[(2002, 3, spell(3, 0xCC))]));
    let control_report = overlay_database(&base, "base", &[control]);
    assert!(control_report.ignored.is_empty());
    assert_eq!(control_report.appended_records, 1);
}

#[test]
fn a_version_no_loader_opens_is_ignored() {
    // The train opens 2002 at version 3 only. A mod at version 4 is a version the original would
    // not read; the negative control is the same mod at version 3.
    let base = Database::parse(&cff(&[(2002, 3, spell(1, 0xAA))])).unwrap();
    let wrong = mod_db("m", &cff(&[(2002, 4, spell(2, 0xBB))]));
    let report = overlay_database(&base, "base", &[wrong]);
    assert_eq!(report.ignored.len(), 1);
    assert_eq!(report.ignored[0].reason, IgnoredReason::VersionNotOpened);
    assert_eq!(report.replaced_records, 0);
    assert_eq!(report.appended_records, 0);
    assert_eq!(report.merged_records, 1);

    let right = mod_db("m", &cff(&[(2002, 3, spell(2, 0xBB))]));
    let control = overlay_database(&base, "base", &[right]);
    assert!(control.ignored.is_empty());
    assert_eq!(control.appended_records, 1);
}

#[test]
fn the_loader_train_is_the_measured_one() {
    use sf_mod::loader::{self, LoaderKey, MOD_DB_LOADER_STEPS};
    // 25 `call` instructions at 0x0064C34A…0x0064C430, expanded to 27 opens (0x0064BE70
    // opens 0x07F9 twice and 0x07FA once).
    assert_eq!(MOD_DB_LOADER_STEPS.len(), 27);
    let ids: std::collections::BTreeSet<u16> =
        MOD_DB_LOADER_STEPS.iter().map(|s| s.chunk_id).collect();
    assert_eq!(ids.len(), 25);
    let pairs: std::collections::BTreeSet<(u16, u16)> = MOD_DB_LOADER_STEPS
        .iter()
        .map(|s| (s.chunk_id, s.version))
        .collect();
    assert_eq!(pairs.len(), 26, "0x07E0 v3 is opened by two loaders");
    let loaders: std::collections::BTreeSet<u32> =
        MOD_DB_LOADER_STEPS.iter().map(|s| s.loader).collect();
    assert_eq!(loaders.len(), 25, "one address per call instruction");

    // The three ids this workpackage settled the divergence over.
    for id in [2012u16, 2025, 2026] {
        assert!(!loader::opens_id(id), "{id} is not in the train");
    }
    // The shipped example's eight opened chunks, at their shipped versions.
    for (id, version) in [
        (2002u16, 3u16),
        (2054, 5),
        (2005, 9),
        (2003, 4),
        (2013, 1),
        (2016, 3),
        (2024, 8),
        (2042, 1),
    ] {
        assert!(loader::opens(id, version), "{id} v{version} is opened");
    }
    assert!(!loader::opens(2002, 4));
    // The one key-width correction against the peer table: 0x07DE keys on the u16 at offset 0
    // (movzwl at 0x0064B96A, 16-bit tree compare at 0x0064B980), not a u32.
    let item_spells = MOD_DB_LOADER_STEPS
        .iter()
        .find(|s| s.chunk_id == 2014)
        .unwrap();
    assert_eq!(item_spells.key, LoaderKey::U16);
    // The two passes over 0x07E0 are both recorded; the second keys the handle at offset 4.
    assert_eq!(
        MOD_DB_LOADER_STEPS
            .iter()
            .filter(|s| s.chunk_id == 2016)
            .count(),
        2
    );
    assert!(MOD_DB_LOADER_STEPS
        .iter()
        .any(|s| s.key == LoaderKey::Handle));
}

#[test]
fn the_rule_is_carried_on_the_report_and_is_ours() {
    let base = Database::parse(&cff(&[(2002, 3, spell(1, 0xAA))])).unwrap();
    let report = overlay_database(&base, "base", &[]);
    assert!(
        report.rule.contains("ours"),
        "the identity rule is ours and must say so: {}",
        report.rule
    );
    assert!(
        report.rule.contains("measured"),
        "the chunk set is measured and must say so: {}",
        report.rule
    );
}

#[test]
fn no_mods_means_the_merged_database_greater_than_or_equal_to_the_base_and_deterministic() {
    let bytes = cff(&[(2002, 3, spell(1, 0xAA)), (2054, 5, spell_line(2, 0xBB))]);
    let base = Database::parse(&bytes).unwrap();
    let a = overlay_database(&base, "base", &[]);
    let b = overlay_database(&base, "base", &[]);
    assert_eq!(a.merged_records, a.base_records);
    assert_eq!(a.merged_records, 2);
    assert_eq!(a.appended_records, 0);
    assert_eq!(a.appended_chunks, 0);
    assert_eq!(a.merged_hash, b.merged_hash, "the hash is deterministic");
    // A mod with a record changes the hash; the negative control is the empty mod list above.
    let modded = mod_db("m", &cff(&[(2002, 3, spell(3, 0xCC))]));
    let c = overlay_database(&base, "base", &[modded]);
    assert_ne!(a.merged_hash, c.merged_hash);
}

#[test]
fn the_real_mod_is_measured_against_the_retail_database() {
    let Some(install) = install_dir() else {
        println!("skip: SPELLFORCE_INSTALL unset");
        return;
    };
    let base_path = {
        let shard = install.join("shard0").join("data").join("GameData.cff");
        if shard.is_file() {
            shard
        } else {
            install.join("data").join("GameData.cff")
        }
    };
    if !base_path.is_file() {
        println!("skip: no GameData.cff under the install");
        return;
    }
    let Some(root) = install.parent() else {
        println!("skip: no tree root above the install");
        return;
    };
    let mod_path = root
        .join("mods")
        .join("examples")
        .join("dwarf_tower")
        .join("dwarf_tower_dependency.cff");
    if !mod_path.is_file() {
        println!("skip: the dwarf_tower example is absent");
        return;
    }
    let base = Database::load(&base_path).unwrap();
    let mod_bytes = std::fs::read(&mod_path).unwrap();
    let report = overlay_database(&base, "base", &[mod_db("dwarf_tower", &mod_bytes)]);

    // What the mod contributes.
    assert_eq!(report.mods.len(), 1);
    assert_eq!(
        report.mods[0].chunks, 11,
        "the mod container carries 11 chunks"
    );
    assert_eq!(report.mods[0].records, 90, "and 90 records across them");
    assert_eq!(report.mods[0].undecoded, 0);
    assert_eq!(report.mods[0].bytes, 11_226);

    // The engine gate: 2012 (3 records), 2025 (2) and 2026 (1) are not opened by 0x0064C230,
    // so six of the ninety records are not composed. Moved from `appended 90 / touched 11 /
    // list_valued [2012, 2016, 2025, 2026, 2042]` when the gate landed.
    assert_eq!(report.mods[0].ignored_chunks, 3);
    assert_eq!(report.mods[0].ignored_records, 6);
    let ignored: Vec<(u16, IgnoredReason, usize)> = report
        .ignored
        .iter()
        .map(|c| (c.id, c.reason, c.records))
        .collect();
    assert_eq!(
        ignored,
        vec![
            (2012, IgnoredReason::NotInTrain, 3),
            (2025, IgnoredReason::NotInTrain, 2),
            (2026, IgnoredReason::NotInTrain, 1),
        ]
    );

    // What the merge reports. The mod adds content only: no base record is replaced.
    assert_eq!(report.base_chunks, 49);
    // 252,340 − 2,857 − 615 + 232 + 55: chunks 2030/2057 now read the oracle's variable-length
    // split (E-19), so the base loses 3,185 records.
    assert_eq!(report.base_records, 249_155);
    assert_eq!(
        report.merged_chunks, 49,
        "every opened mod chunk id is a base chunk id"
    );
    assert_eq!(
        report.merged_records, 249_239,
        "249,155 base + 84 composed mod records (90 minus the 6 the engine gate ignored)"
    );
    assert_eq!(
        report.replaced_records, 0,
        "the mod introduces new ids only"
    );
    assert_eq!(report.appended_records, 84);
    assert_eq!(report.appended_chunks, 0);
    assert_eq!(report.touched.len(), 8, "eight of eleven chunks are opened");
    assert_eq!(
        report.list_valued_chunks,
        vec![2016, 2042],
        "the base key repeats for both; 2012/2025/2026 are no longer touched"
    );

    // A pinned fingerprint of the merged state (read as: this build, this rule, these bytes).
    // Moved from `690b028eca1c1542` when chunks 2030/2057 became variable-length (E-19), then
    // from `4cc64b4079d4cf14` to `ecff6e50572cba78` when the engine gate stopped composing
    // 2012/2025/2026 and six records left the dump.
    assert_eq!(report.merged_hash, "ecff6e50572cba78");

    // The identity field is the declared one, and the mod's records are marked as such.
    let spells = report.merged.iter().find(|t| t.id == 2002).unwrap();
    assert_eq!(spells.identity_field, Some("SpellID"));
    assert_eq!(spells.base_records, 3456);
    assert_eq!(spells.records.len(), 3457);
    assert_eq!(
        spells
            .records
            .iter()
            .filter(|r| r.from_mod == Some(0))
            .count(),
        1
    );
}
