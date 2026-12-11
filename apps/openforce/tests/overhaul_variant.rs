// SPDX-License-Identifier: GPL-3.0-or-later
//! A synthetic overhaul built from the corpus (MOD-02-29 .. MOD-02-39), never committed: a
//! modified `GameData.cff` (a changed unit stat, a NEW item row, a NEW platform reached by a
//! changed portal), a renamed copy of a map under the new platform, a platform script folder and
//! a changed script line. It proves the variant is listed, mounts for one session only, reaches
//! its new map through the portal tables and leaves the original untouched. Skips without the
//! install and the corpus (`SPELLFORCE_INSTALL`, `SPELLFORCE_CORPUS`).
//!
//! `cargo test -p openforce --test overhaul_variant generate_overhaul_fixture -- --ignored`
//! writes the same overhaul to `target/overhaul19/root` for the scenario `overhaul_variant`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_io::chunkfile::ChunkFile;
use sf_mod::{variant, ModSet};
use sf_scriptapi::files::ScriptFiles;

const ID: &str = "synthetic";
const NEW_PLATFORM: u32 = 9000;
const NEW_MAP_FILE: &str = "Campaign\\900_variant_liannon";
const NEW_ITEM: u16 = 60001;
const PORTAL_TO_LIANNON: u16 = 1117;
const SCRIPT_MARK: &str = "-- synthetic overhaul line";

fn env_dir(name: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os(name).filter(|v| !v.is_empty())?);
    dir.is_dir().then_some(dir)
}

fn install_and_corpus() -> Option<(PathBuf, PathBuf)> {
    let install = env_dir("SPELLFORCE_INSTALL")?;
    let corpus = env_dir("SPELLFORCE_CORPUS")?;
    (install.join("pak").is_dir()
        && install.join("data").join("GameData.cff").is_file()
        && corpus.join("map").is_dir())
    .then_some((install, corpus))
}

fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// Rewrite one chunk's decoded payload and every other chunk byte for byte.
fn patch_chunk(cff: &[u8], chunk_id: u32, edit: &dyn Fn(&mut Vec<u8>)) -> Vec<u8> {
    let mut file = ChunkFile::parse(cff).unwrap();
    let mut stored: Vec<Vec<u8>> = (0..file.len())
        .map(|i| {
            let d = *file.descriptor(i).unwrap();
            file.stored_payload(&d, cff).unwrap()
        })
        .collect();
    let mut patched = false;
    #[allow(clippy::needless_range_loop)]
    for i in 0..file.len() {
        if file.descriptor(i).unwrap().id == chunk_id {
            let mut data = file.payload_at(i, cff).unwrap();
            edit(&mut data);
            stored[i] = file.set_payload(i, &data).unwrap();
            patched = true;
        }
    }
    assert!(patched, "chunk {chunk_id} is in the database");
    file.write(&stored)
}

/// What the generator changed, for the assertions.
struct Facts {
    unit_row: usize,
    unit_armour_before: u16,
    unit_armour_after: u16,
    items_before: usize,
}

/// The patched database of the synthetic overhaul.
fn build_database(install_cff: &Path) -> (Vec<u8>, Facts) {
    let cff = std::fs::read(install_cff).unwrap();
    // 1. A changed unit stat: the armour of the first unit row (`ACBase`, record offset 21).
    let unit_row = 0usize;
    let read_armour = |data: &[u8]| {
        let at = unit_row * 64 + 21;
        u16::from_le_bytes([data[at], data[at + 1]])
    };
    let before = {
        let db = sf_data::Database::parse(&cff).unwrap();
        let value = db
            .table(2024)
            .unwrap()
            .iter()
            .next()
            .unwrap()
            .u16("ACBase")
            .unwrap();
        value
    };
    let after = before.wrapping_add(7);
    let cff = patch_chunk(&cff, 2024, &|data| {
        assert_eq!(read_armour(data), before, "the armour sits at offset 21");
        let at = unit_row * 64 + 21;
        data[at..at + 2].copy_from_slice(&after.to_le_bytes());
    });
    // 2. A NEW item row: the last row cloned under a new id with a new sale price.
    let items_before = {
        let db = sf_data::Database::parse(&cff).unwrap();
        let count = db.table(2003).unwrap().len();
        count
    };
    let cff = patch_chunk(&cff, 2003, &|data| {
        let last = data.len() - 22;
        let mut row = data[last..].to_vec();
        row[0..2].copy_from_slice(&NEW_ITEM.to_le_bytes());
        row[17..21].copy_from_slice(&123_456u32.to_le_bytes());
        data.extend_from_slice(&row);
    });
    // 3. A NEW platform (table 2052, 71-byte rows): Liannon's row under a new id and file.
    let cff = patch_chunk(&cff, 2052, &|data| {
        let db_rows = data.len() / 71;
        let mut row = None;
        for r in 0..db_rows {
            let at = r * 71;
            if u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) == 1 {
                row = Some(data[at..at + 71].to_vec());
            }
        }
        let mut row = row.expect("platform 1 (Liannon) is in table 2052");
        row[0..4].copy_from_slice(&NEW_PLATFORM.to_le_bytes());
        row[5..69].fill(0);
        row[5..5 + NEW_MAP_FILE.len()].copy_from_slice(NEW_MAP_FILE.as_bytes());
        data.extend_from_slice(&row);
    });
    // 4. Greyfell's portal 1117 leads to the new platform (table 2053, 13-byte rows).
    let cff = patch_chunk(&cff, 2053, &|data| {
        let mut hit = false;
        for r in 0..data.len() / 13 {
            let at = r * 13;
            if u16::from_le_bytes([data[at], data[at + 1]]) == PORTAL_TO_LIANNON {
                data[at + 2..at + 6].copy_from_slice(&NEW_PLATFORM.to_le_bytes());
                hit = true;
            }
        }
        assert!(hit, "portal {PORTAL_TO_LIANNON} is in table 2053");
    });
    (
        cff,
        Facts {
            unit_row,
            unit_armour_before: before,
            unit_armour_after: after,
            items_before,
        },
    )
}

/// Write the synthetic overhaul under `root\mods\synthetic` and return what it changed.
fn write_overhaul(root: &Path, install: &Path, corpus: &Path) -> Facts {
    let dir = root.join("mods").join(ID);
    let _ = std::fs::remove_dir_all(&dir);
    write(
        &dir.join("sfmod.json"),
        br#"{"id":"synthetic","name":"Synthetic Overhaul","version":"1.0","kind":"overhaul","author":"a test","description":"Built from the corpus by a test; never shipped."}"#,
    );
    let game = dir.join("game");
    let (cff, facts) = build_database(&install.join("data").join("GameData.cff"));
    write(&game.join("data").join("GameData.cff"), &cff);
    // A renamed copy of Liannon, the map the new platform names.
    let liannon =
        std::fs::read(corpus.join("map").join("campaign").join("001_liannon.map")).unwrap();
    write(
        &game
            .join("map")
            .join("campaign")
            .join("900_variant_liannon.map"),
        &liannon,
    );
    // The new platform's scripts: Liannon's own, under the new platform's folder.
    let p1 = corpus.join("script").join("p1");
    for entry in std::fs::read_dir(&p1).unwrap().flatten() {
        if entry.path().is_file() {
            let name = entry.file_name();
            write(
                &game.join("script").join("p9000").join(name),
                &std::fs::read(entry.path()).unwrap(),
            );
        }
    }
    // A changed script line: the install's `script/p63/Ai.lua` with one more comment line.
    let files = ScriptFiles::open(install).unwrap();
    let mut ai = files
        .read("script/p63/Ai.lua")
        .expect("the install's Ai.lua");
    ai.extend_from_slice(format!("\n{SCRIPT_MARK}\n").as_bytes());
    write(&game.join("script").join("p63").join("Ai.lua"), &ai);
    facts
}

/// Where a scenario's `# env` line looks for a generated fixture: the checkout's own `target/`,
/// whatever `CARGO_TARGET_DIR` built the generator. (The gate builds under its own target folder,
/// so a fixture written there was one no scenario found: the 0.2.0 run's three overhaul failures.)
fn scenario_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/overhaul19")
        .join(name)
}

fn scratch(name: &str) -> PathBuf {
    let root = target_dir().join("overhaul19").join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
#[ignore = "generator: writes target/overhaul19/root for the scenario"]
fn generate_overhaul_fixture() {
    let Some((install, corpus)) = install_and_corpus() else {
        println!("skip: no install / corpus");
        return;
    };
    let root = scenario_fixture("root");
    let facts = write_overhaul(&root, &install, &corpus);
    println!(
        "wrote {} (armour {} -> {})",
        root.display(),
        facts.unit_armour_before,
        facts.unit_armour_after
    );
}

/// MOD-02-32: the overhaul is listed by its manifest's title; a plain mod and a folder without
/// `game\` are not variants.
#[test]
fn the_overhaul_is_listed_with_its_title() {
    let Some((install, corpus)) = install_and_corpus() else {
        return;
    };
    let root = scratch("list");
    write_overhaul(&root, &install, &corpus);
    let scan = variant::list(&root);
    assert_eq!(scan.variants.len(), 1, "{:?}", scan.notes);
    assert_eq!(scan.variants[0].id, ID);
    assert_eq!(scan.variants[0].title, "Synthetic Overhaul");
    assert!(scan.variants[0].data_cff().is_some());
    // The overhaul is never part of the mod list: the list entry is skipped with a note.
    write(
        &root.join("mods.json"),
        br#"{ "mods": [ { "id": "synthetic", "path": "mods/synthetic" } ] }"#,
    );
    let set = ModSet::resolve_with(&root, None);
    assert!(set.is_empty(), "an overhaul is not a mod");
    assert!(
        set.notes().iter().any(|n| n.contains("overhaul")),
        "{:?}",
        set.notes()
    );
}

/// MOD-02-33, -35: the variant's database is the session's; without the variant it is the
/// install's own, and the mount changes nothing afterwards.
#[test]
fn the_variants_data_is_used_for_its_session_only() {
    let Some((install, corpus)) = install_and_corpus() else {
        return;
    };
    let root = scratch("session");
    let facts = write_overhaul(&root, &install, &corpus);
    let cff = install.join("data").join("GameData.cff");

    let original = ModSet::resolve_with(&root, None);
    assert!(original.is_empty() && original.variant().is_none());
    assert_eq!(original.hash(), "");
    let base = original.load_database(&cff).unwrap();

    let session = ModSet::resolve_with(&root, Some(ID));
    assert_eq!(session.variant().map(|v| v.id.as_str()), Some(ID));
    assert_eq!(session.ids(), [variant::save_marker(ID)]);
    assert!(!session.hash().is_empty());
    let over = session.load_database(&cff).unwrap();

    // The changed unit stat is read, the original's is not.
    let armour = |db: &sf_data::Database| {
        db.table(2024)
            .unwrap()
            .iter()
            .nth(facts.unit_row)
            .unwrap()
            .u16("ACBase")
            .unwrap()
    };
    assert_eq!(armour(&base), facts.unit_armour_before);
    assert_eq!(armour(&over), facts.unit_armour_after);
    // The NEW item row exists only in the variant.
    let has_item = |db: &sf_data::Database| {
        db.table(2003)
            .unwrap()
            .iter()
            .any(|r| r.u16("ItemID") == Some(NEW_ITEM))
    };
    assert!(!has_item(&base));
    assert!(has_item(&over));
    assert_eq!(over.table(2003).unwrap().len(), facts.items_before + 1);
    let price = over
        .table(2003)
        .unwrap()
        .iter()
        .find(|r| r.u16("ItemID") == Some(NEW_ITEM))
        .and_then(|r| r.u32("MerchantSalesPrice"));
    assert_eq!(price, Some(123_456));
    // The reader says the patched database is clean.
    let report = variant::inspect_database(&session.variant().unwrap().data_cff().unwrap());
    assert!(report.is_clean(), "{:?}", report.lines());

    // The same process, the original again: nothing stayed behind.
    let again = ModSet::resolve_with(&root, None)
        .load_database(&cff)
        .unwrap();
    assert_eq!(armour(&again), facts.unit_armour_before);
    assert!(!has_item(&again));
    // Two sessions of the variant agree to the byte (the hash names the files, not the place).
    assert_eq!(session.hash(), ModSet::resolve_with(&root, Some(ID)).hash());
    // A missing variant leaves the original running, with a note.
    let missing = ModSet::resolve_with(&root, Some("nonesuch"));
    assert!(missing.variant().is_none());
    assert!(missing.notes().iter().any(|n| n.contains("not installed")));
}

/// MOD-02-36: the new map is reached the way the original reaches one: the portal row names the
/// new platform, table 2052 names its file, and the file resolves through the variant's map root.
#[test]
fn the_new_map_is_reached_through_its_portal() {
    let Some((install, corpus)) = install_and_corpus() else {
        return;
    };
    let root = scratch("portal");
    write_overhaul(&root, &install, &corpus);
    let cff = install.join("data").join("GameData.cff");

    let original = ModSet::resolve_with(&root, None);
    let original_tables =
        sf_game::CampaignTables::from_database(&original.load_database(&cff).unwrap());
    assert_eq!(
        original_tables.target(PORTAL_TO_LIANNON).unwrap().platform,
        1
    );
    assert_eq!(original_tables.map_file(NEW_PLATFORM), None);

    let session = ModSet::resolve_with(&root, Some(ID));
    let tables = sf_game::CampaignTables::from_database(&session.load_database(&cff).unwrap());
    let target = tables
        .target(PORTAL_TO_LIANNON)
        .expect("the portal still exists");
    assert_eq!(target.platform, NEW_PLATFORM);
    let file = tables
        .map_file(target.platform)
        .expect("the new platform names a map");
    assert_eq!(file, NEW_MAP_FILE);
    assert_eq!(
        tables.platform_of_map("map\\Campaign\\900_variant_liannon.map"),
        Some(NEW_PLATFORM)
    );
    // The map resolves through the roots a game uses: the variant's first, then the base.
    let rel = format!("map/{}.map", file.replace('\\', "/"));
    let mut roots = session.map_roots();
    roots.push(corpus.clone());
    roots.push(install.clone());
    let found = sf_mod::MapSources::new(&roots)
        .find(&rel)
        .expect("the new map is found");
    assert!(
        found.starts_with(root.join("mods").join(ID).join("game")),
        "{found:?}"
    );
    let doc = sf_map::MapDocument::load(&found).expect("the new map loads");
    assert!(!doc.views.start_points.is_empty());
    // The original's roots do not find it.
    let mut base_roots = original.map_roots();
    base_roots.push(corpus.clone());
    base_roots.push(install.clone());
    assert!(sf_mod::MapSources::new(&base_roots).find(&rel).is_none());
    // The original's own Liannon is still the original's under both.
    assert!(sf_mod::MapSources::new(&roots)
        .find("map/campaign/001_liannon.map")
        .is_some());
}

/// MOD-02-33: a script of the variant shadows the install's for its session; the platform
/// folder only the variant has is served; the original is unchanged.
#[test]
fn the_variants_scripts_shadow_the_installs_for_its_session() {
    let Some((install, corpus)) = install_and_corpus() else {
        return;
    };
    let root = scratch("scripts");
    write_overhaul(&root, &install, &corpus);

    let plain = ScriptFiles::open(&install).unwrap();
    let base_ai = plain.read("script/p63/Ai.lua").unwrap();
    assert!(!String::from_utf8_lossy(&base_ai).contains(SCRIPT_MARK));
    assert!(plain.read("script/p9000/n0.lua").is_none());

    let session = ModSet::resolve_with(&root, Some(ID));
    let files = ScriptFiles::open_mounted(
        &install,
        &|vfs| {
            assert!(session.mount_scripts(vfs).is_empty());
        },
        None,
    )
    .unwrap();
    let ai = files.read("script/p63/Ai.lua").unwrap();
    assert!(
        String::from_utf8_lossy(&ai).contains(SCRIPT_MARK),
        "the variant's line is served"
    );
    // A script the variant does not carry is the install's.
    assert_eq!(
        files.read("script/p63/n2.lua"),
        plain.read("script/p63/n2.lua")
    );
    assert!(
        files.read("script/p9000/Ai.lua").is_some() || files.read("script/p9000/n0.lua").is_some()
    );

    // The original session, resolved after: the install's line only.
    let original = ModSet::resolve_with(&root, None);
    let files = ScriptFiles::open_mounted(
        &install,
        &|vfs| {
            let _ = original.mount_scripts(vfs);
        },
        None,
    )
    .unwrap();
    assert_eq!(files.read("script/p63/Ai.lua").unwrap(), base_ai);
}

/// MOD-02-34: saves of a variant go to its own folder, never the original's.
#[test]
fn saves_go_to_the_variants_folder() {
    let save_root = Path::new("SAVE");
    let own = variant::save_folder(save_root, ID);
    assert_eq!(own, save_root.join("variants").join(ID));
    assert_ne!(own, save_root);
    assert!(!own.starts_with(save_root.join("campaign2")));
}

// ---- containment of the converted overrides (MOD-02-40) -----------------------------------

/// One `.ofpak` as the setup's pipeline writes a mod package: the files at their logical paths,
/// a manifest and the index.
fn write_pak(path: &Path, id: &str, files: Vec<(&str, Vec<u8>)>) {
    let mut all: Vec<(String, Vec<u8>)> = files
        .into_iter()
        .map(|(rel, bytes)| (rel.to_string(), bytes))
        .collect();
    all.push((
        "sfmod.json".to_string(),
        format!(r#"{{"id":"{id}","version":"1"}}"#).into_bytes(),
    ));
    let bytes = sf_mod::package::build(id, "1", None, all).unwrap();
    write(path, &bytes);
}

/// What the script host reads of `rel` under a set (the mods' script folders and packs mounted
/// over the install's paks).
fn read_script(install: &Path, set: &ModSet, rel: &str) -> Vec<u8> {
    let files = ScriptFiles::open_mounted(
        install,
        &|vfs| {
            let _ = set.mount_scripts(vfs);
        },
        None,
    )
    .unwrap();
    files.read(rel).unwrap_or_default()
}

const FILE: &str = "script/p63/Ai.lua";

fn contained_world(root: &Path) -> (PathBuf, PathBuf) {
    // A variant with a converted override, a campaign with its own, and a global mod.
    let variant_dir = root.join("mods").join("pakvariant");
    write(
        &variant_dir.join("sfmod.json"),
        br#"{"id":"pakvariant","name":"Pak Variant","kind":"overhaul"}"#,
    );
    std::fs::create_dir_all(variant_dir.join("game")).unwrap();
    write_pak(
        &variant_dir.join("overrides").join("a.ofpak"),
        "pakvariant-a",
        vec![(FILE, b"-- bytes of the variant's ofpak".to_vec())],
    );
    let campaign_dir = root.join("campaigns").join("camp");
    write(&campaign_dir.join("campaign.json"), b"{}");
    write_pak(
        &campaign_dir.join("overrides").join("a.ofpak"),
        "camp-a",
        vec![(FILE, b"-- bytes of the campaign's ofpak".to_vec())],
    );
    (variant_dir, campaign_dir)
}

/// MOD-02-40: a file a campaign's `.ofpak` overrides reads the campaign's bytes only inside that
/// campaign, the variant's inside the variant, and the base bytes in the original, one process,
/// one after the other; the mods of the Mods page win over both while they are on.
#[test]
fn a_campaigns_and_a_variants_override_is_contained_to_its_session() {
    let Some((install, corpus)) = install_and_corpus() else {
        return;
    };
    let _ = corpus;
    let root = scratch("contained");
    let (_variant_dir, campaign_dir) = contained_world(&root);
    let base = read_script(&install, &ModSet::resolve_session(&root, None, None), FILE);
    assert!(
        !base.starts_with(b"-- bytes of"),
        "the base is the install's"
    );

    // Inside the campaign: its bytes.
    let in_campaign = ModSet::resolve_session(&root, None, Some(&campaign_dir));
    assert_eq!(
        read_script(&install, &in_campaign, FILE),
        b"-- bytes of the campaign's ofpak"
    );
    assert_eq!(in_campaign.session_ids(), ["campaign:camp"]);
    // Back at the menu (the original, same process): the base bytes again.
    let original = ModSet::resolve_session(&root, None, None);
    assert_eq!(read_script(&install, &original, FILE), base);
    assert!(original.session_ids().is_empty());
    // Another campaign or variant never sees it.
    let in_variant = ModSet::resolve_session(&root, Some("pakvariant"), None);
    assert_eq!(
        read_script(&install, &in_variant, FILE),
        b"-- bytes of the variant's ofpak"
    );
    assert_eq!(in_variant.session_ids(), ["overhaul:pakvariant"]);
    // A campaign inside a variant: the campaign's layer is the later one and wins.
    let both = ModSet::resolve_session(&root, Some("pakvariant"), Some(&campaign_dir));
    assert_eq!(
        read_script(&install, &both, FILE),
        b"-- bytes of the campaign's ofpak"
    );
    assert_eq!(both.session_ids(), ["overhaul:pakvariant", "campaign:camp"]);

    // A global mod of the Mods page applies on top of the session's layers (it is later).
    write(
        &root.join("mods.json"),
        br#"{ "mods": [ { "id": "global", "path": "mods/global" } ] }"#,
    );
    write(
        &root.join("mods").join("global").join("sfmod.json"),
        br#"{"id":"global"}"#,
    );
    write(
        &root
            .join("mods")
            .join("global")
            .join("script")
            .join("p63")
            .join("Ai.lua"),
        b"-- bytes of the global mod",
    );
    let with_mod = ModSet::resolve_session(&root, Some("pakvariant"), Some(&campaign_dir));
    assert_eq!(
        read_script(&install, &with_mod, FILE),
        b"-- bytes of the global mod"
    );
    assert_eq!(
        with_mod.ids(),
        [
            "overhaul:pakvariant",
            "overhaul:pakvariant#a",
            "campaign:camp#a",
            "global"
        ]
    );
    // ... and the original without the session sees the mod over the base, not the layers.
    let mod_only = ModSet::resolve_session(&root, None, None);
    assert_eq!(
        read_script(&install, &mod_only, FILE),
        b"-- bytes of the global mod"
    );
}

/// MOD-02-40 through the process-wide session the menu sets: mounted while a campaign runs,
/// gone after the return to the menu. (The only test of this file that uses it.)
#[test]
fn the_menus_session_mounts_and_unmounts_a_campaigns_overrides() {
    let Some((install, _corpus)) = install_and_corpus() else {
        return;
    };
    let root = scratch("menu-session");
    let (_v, campaign_dir) = contained_world(&root);
    variant::set_active(None);
    variant::set_campaign_payload(None);
    let original = read_script(&install, &ModSet::resolve(&root), FILE);
    variant::set_campaign_payload(Some(&campaign_dir));
    assert_eq!(
        read_script(&install, &ModSet::resolve(&root), FILE),
        b"-- bytes of the campaign's ofpak"
    );
    variant::set_campaign_payload(None);
    assert_eq!(
        read_script(&install, &ModSet::resolve(&root), FILE),
        original
    );
}

/// MOD-02-40: a variant's `GameData.cff` may come in its `.ofpak` as well.
#[test]
fn a_variants_database_may_come_from_its_ofpak() {
    let Some((install, corpus)) = install_and_corpus() else {
        return;
    };
    let root = scratch("pakdb");
    let (cff, facts) = build_database(&install.join("data").join("GameData.cff"));
    let dir = root.join("mods").join("pakdb");
    write(
        &dir.join("sfmod.json"),
        br#"{"id":"pakdb","name":"Pak Database","kind":"overhaul"}"#,
    );
    std::fs::create_dir_all(dir.join("game")).unwrap();
    write_pak(
        &dir.join("overrides").join("data.ofpak"),
        "pakdb-data",
        vec![("data/GameData.cff", cff)],
    );
    let _ = corpus;
    let cff_path = install.join("data").join("GameData.cff");
    let over = ModSet::resolve_session(&root, Some("pakdb"), None)
        .load_database(&cff_path)
        .unwrap();
    let armour = over
        .table(2024)
        .unwrap()
        .iter()
        .nth(facts.unit_row)
        .unwrap()
        .u16("ACBase");
    assert_eq!(armour, Some(facts.unit_armour_after));
    let base = ModSet::resolve_session(&root, None, None)
        .load_database(&cff_path)
        .unwrap();
    let armour = base
        .table(2024)
        .unwrap()
        .iter()
        .nth(facts.unit_row)
        .unwrap()
        .u16("ACBase");
    assert_eq!(armour, Some(facts.unit_armour_before));
}

/// MOD-02-33, -40: the variant's loose and converted files of any folder (here `texture/`) are
/// served through the full mount, for its session only.
#[test]
fn a_variants_texture_is_served_for_its_session_only() {
    let Some((install, _corpus)) = install_and_corpus() else {
        return;
    };
    let root = scratch("texture");
    let dir = root.join("mods").join("texvariant");
    write(
        &dir.join("sfmod.json"),
        br#"{"id":"texvariant","name":"Texture Variant","kind":"overhaul"}"#,
    );
    write(
        &dir.join("game").join("texture").join("zz_loose.tga"),
        b"loose bytes",
    );
    write_pak(
        &dir.join("overrides").join("t.ofpak"),
        "texvariant-t",
        vec![("texture/zz_packed.dds", b"packed bytes".to_vec())],
    );
    let read = |set: &ModSet, key: &str| -> Option<Vec<u8>> {
        let files = ScriptFiles::open_mounted(
            &install,
            &|vfs| {
                let _ = set.mount(vfs);
            },
            None,
        )
        .unwrap();
        files.read(key)
    };
    let session = ModSet::resolve_session(&root, Some("texvariant"), None);
    assert_eq!(
        read(&session, "texture/zz_loose.tga").as_deref(),
        Some(&b"loose bytes"[..])
    );
    assert_eq!(
        read(&session, "texture/zz_packed.dds").as_deref(),
        Some(&b"packed bytes"[..])
    );
    let original = ModSet::resolve_session(&root, None, None);
    assert_eq!(read(&original, "texture/zz_loose.tga"), None);
    assert_eq!(read(&original, "texture/zz_packed.dds"), None);
}

// ---- one resolver for the converted assets (MOD-02-40, docs/MODS.md 9) -------------------

fn mod_package(path: &Path, id: &str, kind: &str, files: Vec<(&str, Vec<u8>)>) {
    let mut all: Vec<(String, Vec<u8>)> = files
        .into_iter()
        .map(|(rel, bytes)| (rel.to_string(), bytes))
        .collect();
    all.push((
        "sfmod.json".to_string(),
        format!(r#"{{"id":"{id}","name":"{id}","version":"1","kind":"{kind}"}}"#).into_bytes(),
    ));
    write(path, &sf_mod::package::build(id, "1", None, all).unwrap());
}

fn enable(root: &Path, ids: &[(&str, bool)]) {
    let entries: Vec<String> = ids
        .iter()
        .map(|(id, on)| {
            format!(r#"{{ "id": "{id}", "path": "mods/{id}.ofpak", "enabled": {on} }}"#)
        })
        .collect();
    write(
        &root.join("mods.json"),
        format!(r#"{{ "mods": [ {} ] }}"#, entries.join(",")).as_bytes(),
    );
}

const TEX: &str = "textures_hd/zz_tex.ktx2";
const MODEL: &str = "models_hd/zz_model.glb";
const SOUND: &str = "audio/sound/zz_sound.opus";

/// What the game's loaders see of the three files now: the curated folder's sources (textures,
/// HD models) and the sound system's mount (audio), under the layers registered.
fn seen(root: &Path, gamedata: &sf_assets::GamedataDir, set: &ModSet) -> [Vec<u8>; 3] {
    let _ = root;
    let sources = gamedata.sources();
    let texture = gamedata
        .hd_texture_bytes(&sources, "zz_tex")
        .unwrap_or_default();
    let model = gamedata
        .hd_model_bytes(&sources, "zz_model")
        .unwrap_or_default();
    let mut vfs = sf_io::vfs::Vfs::new();
    vfs.add_directory("", &gamedata.root().join("audio"))
        .unwrap();
    assert!(set.mount_audio(&mut vfs).is_empty());
    let sound = vfs.read_virtual("sound/zz_sound.opus").unwrap_or_default();
    [texture, model, sound]
}

/// A mod package's texture, HD model and audio replace the base ones in the loaders the game
/// uses, a later mod wins, disabling restores the base; a variant's or a campaign's own packages
/// are the layer under the mods and contained to their session.
#[test]
fn the_one_resolver_serves_a_mods_textures_models_and_audio_and_disabling_restores_them() {
    let root = scratch("assets");
    let gd = root.join("gamedata");
    write(&gd.join(TEX), b"base tex");
    write(&gd.join(MODEL), b"base glb");
    write(&gd.join(SOUND), b"base opus");
    let gamedata = sf_assets::GamedataDir::at(&gd);
    let triple = |tex: &str, glb: &str, opus: &str| {
        vec![
            (TEX, tex.as_bytes().to_vec()),
            (MODEL, glb.as_bytes().to_vec()),
            (SOUND, opus.as_bytes().to_vec()),
        ]
    };
    mod_package(
        &root.join("mods/early.ofpak"),
        "early",
        "overlay",
        triple("early tex", "early glb", "early opus"),
    );
    mod_package(
        &root.join("mods/late.ofpak"),
        "late",
        "overlay",
        triple("late tex", "late glb", "late opus"),
    );
    // A variant and a campaign with converted overrides of their own.
    let variant = root.join("mods").join("v");
    write(
        &variant.join("sfmod.json"),
        br#"{"id":"v","name":"V","kind":"overhaul"}"#,
    );
    std::fs::create_dir_all(variant.join("game")).unwrap();
    mod_package(
        &variant.join("overrides/a.ofpak"),
        "v-a",
        "overhaul",
        triple("variant tex", "variant glb", "variant opus"),
    );
    let campaign = root.join("campaigns").join("c");
    write(&campaign.join("campaign.json"), b"{}");
    mod_package(
        &campaign.join("overrides/a.ofpak"),
        "c-a",
        "campaign",
        triple("campaign tex", "campaign glb", "campaign opus"),
    );

    let check = |session: (Option<&str>, Option<&Path>), mods: &[(&str, bool)], want: &str| {
        enable(&root, mods);
        let set = ModSet::resolve_session(&root, session.0, session.1);
        set.register_asset_layers();
        let [t, m, s] = seen(&root, &gamedata, &set);
        assert_eq!(t, format!("{want} tex").as_bytes(), "texture, want {want}");
        assert_eq!(m, format!("{want} glb").as_bytes(), "model, want {want}");
        assert_eq!(s, format!("{want} opus").as_bytes(), "audio, want {want}");
    };
    sf_assets::gamedata::set_layers(Vec::new());
    // MOD-02-31a (modload50, owner 2026-12-10): a package in `mods\` that the list does not name
    // loads switched on, so an empty list now serves the later package; the base needs both off.
    check((None, None), &[], "late");
    // Both off: the base. One mod on: its files. Both on: the later one. Off again: the base.
    check((None, None), &[("early", false), ("late", false)], "base");
    check((None, None), &[("early", true), ("late", false)], "early");
    check((None, None), &[("early", true), ("late", true)], "late");
    check((None, None), &[("early", false), ("late", true)], "late");
    check((None, None), &[("early", true), ("late", false)], "early");
    check((None, None), &[("early", false), ("late", false)], "base");
    // The session's layers sit under the mods and exist only inside the session.
    check(
        (Some("v"), None),
        &[("early", false), ("late", false)],
        "variant",
    );
    check(
        (None, Some(campaign.as_path())),
        &[("early", false), ("late", false)],
        "campaign",
    );
    check(
        (Some("v"), Some(campaign.as_path())),
        &[("early", false), ("late", false)],
        "campaign",
    );
    check(
        (Some("v"), Some(campaign.as_path())),
        &[("early", true), ("late", false)],
        "early",
    );
    check((None, None), &[("early", false), ("late", false)], "base");
    check(
        (Some("v"), None),
        &[("early", false), ("late", false)],
        "variant",
    );
    check((None, None), &[("early", false), ("late", false)], "base");
    sf_assets::gamedata::set_layers(Vec::new());
}

/// A flat BC7 colour texture, `64 x 64` with its mip chain, as the converter writes one.
fn flat_ktx2(color: [u8; 4]) -> Vec<u8> {
    use sf_image::ktx2::{full_level_count, level_side, AlphaClass, Ktx2Format, Ktx2Image};
    let side = 64u32;
    let levels = (0..full_level_count(side, side))
        .map(|i| {
            let s = level_side(side, i);
            let rgba: Vec<u8> = (0..s * s).flat_map(|_| color).collect();
            sf_assets::bc_encode::encode_bc7(&rgba, s, s, false, |_, _, _| None)
        })
        .collect();
    Ktx2Image {
        format: Ktx2Format::Bc7Srgb,
        width: side,
        height: side,
        levels,
        alpha: AlphaClass::Opaque,
        verdicts: None,
    }
    .write(1)
    .unwrap()
}

/// A tiny mod package of recoloured trees: every `nature_tree_*` texture of the curated folder
/// (converted and HD tier), flat magenta, under the install's own names. Written for the scenario
/// `overhaul_modtexture`; nothing of the game is committed. The folder is `OPENFORCE_GAMEDATA`,
/// else the shard's own conversion - never the player's per-user cache (owner row 2026-11-25) -
/// and its sources are read, so a packed conversion (`textures.ofpak`) serves too.
#[test]
#[ignore = "generator: writes target/overhaul19/texroot for the scenario"]
fn generate_texture_mod_fixture() {
    let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
        println!("skip: no curated game folder ({})", sf_assets::SHARD_HINT);
        return;
    };
    let root = scenario_fixture("texroot");
    let _ = std::fs::remove_dir_all(&root);
    let flat = flat_ktx2([255, 0, 255, 255]);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let sources = gamedata.sources();
    for folder in ["textures", "textures_hd"] {
        let prefix = format!("{folder}/");
        for name in sources.names_under(&prefix) {
            let file = name.trim_start_matches(&prefix);
            if file.starts_with("nature_tree_") && file.ends_with(".ktx2") {
                files.push((name.clone(), flat.clone()));
            }
        }
    }
    if files.is_empty() {
        println!(
            "skip: the curated folder has no tree textures ({})",
            gamedata.root().display()
        );
        return;
    }
    println!("{} recoloured textures", files.len());
    let refs: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
    mod_package(
        &root.join("mods").join("redtrees.ofpak"),
        "redtrees",
        "overlay",
        refs,
    );
    enable(&root, &[("redtrees", true)]);
}

/// MOD-02-29a: what the setup imports is one package per mod. An `overhaul` package is a variant
/// (its database, scripts and converted files are the session's); a `campaign` package is a layer
/// of its own session; neither is a global mod.
#[test]
fn an_overhaul_or_campaign_imported_as_one_package_is_a_session_not_a_mod() {
    let Some((install, _corpus)) = install_and_corpus() else {
        return;
    };
    let root = scratch("package");
    let (cff, facts) = build_database(&install.join("data").join("GameData.cff"));
    mod_package(
        &root.join("mods").join("pkgv.ofpak"),
        "pkgv",
        "overhaul",
        vec![
            ("data/GameData.cff", cff),
            (
                "script/p63/Ai.lua",
                b"-- bytes of the package overhaul".to_vec(),
            ),
            ("textures_hd/zz_tex.ktx2", b"overhaul tex".to_vec()),
        ],
    );
    mod_package(
        &root.join("mods").join("pkgc.ofpak"),
        "pkgc",
        "campaign",
        vec![
            ("campaign.json", b"{}".to_vec()),
            ("textures_hd/zz_tex.ktx2", b"campaign tex".to_vec()),
        ],
    );
    let scan = variant::list(&root);
    assert_eq!(scan.variants.len(), 1, "{:?}", scan.notes);
    assert!(scan.variants[0].is_package());
    // Listed in `mods.json`, neither loads as a mod.
    enable(&root, &[("pkgv", true), ("pkgc", true)]);
    let plain = ModSet::resolve_session(&root, None, None);
    assert!(plain.is_empty(), "{:?}", plain.ids());
    assert!(plain.asset_layers().is_empty());
    assert_eq!(
        plain
            .notes()
            .iter()
            .filter(|n| n.contains("not loaded as a mod"))
            .count(),
        2
    );

    let cff_path = install.join("data").join("GameData.cff");
    let session = ModSet::resolve_session(&root, Some("pkgv"), None);
    assert_eq!(session.session_ids(), ["overhaul:pkgv"]);
    let db = session.load_database(&cff_path).unwrap();
    let armour = db
        .table(2024)
        .unwrap()
        .iter()
        .nth(facts.unit_row)
        .unwrap()
        .u16("ACBase");
    assert_eq!(armour, Some(facts.unit_armour_after));
    assert_eq!(
        read_script(&install, &session, FILE),
        b"-- bytes of the package overhaul"
    );
    let layers = session.asset_layers();
    assert_eq!(layers.len(), 1);
    assert_eq!(
        layers[0].read("textures_hd/zz_tex.ktx2").as_deref(),
        Some(&b"overhaul tex"[..])
    );

    let pack = root.join("mods").join("pkgc.ofpak");
    let campaign = ModSet::resolve_session(&root, None, Some(pack.as_path()));
    assert_eq!(campaign.session_ids(), ["campaign:pkgc"]);
    let layers = campaign.asset_layers();
    assert_eq!(layers.len(), 1);
    assert_eq!(
        layers[0].read("textures_hd/zz_tex.ktx2").as_deref(),
        Some(&b"campaign tex"[..])
    );
    // The original, after both: nothing.
    assert!(ModSet::resolve_session(&root, None, None)
        .asset_layers()
        .is_empty());
}
