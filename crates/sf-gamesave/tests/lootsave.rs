// SPDX-License-Identifier: GPL-3.0-or-later
//! Loot, purses and inventories through saves (SAVE-01-T4): the T-001 saves' hero inventory and
//! purse, the byte-exact round trip, and changed loot state through save and reload (loaded and
//! fresh paths).
//!
//! Needs the install, the unpacked corpus and the T-001 saves; each test skips when one is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_assets::DesDocument;
use sf_game::avatar::HERO_OWNER;
use sf_game::footprint::FootprintCatalog;
use sf_game::loot::LootCatalog;
use sf_game::units::UnitCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_gamesave::fresh::{build_save, retail_map_path, FreshInputs, FreshSpec, Overrides};
use sf_gamesave::lootsave::{self, decode_rows, PAGES};
use sf_gamesave::{load, LoadContext, SaveSession};
use sf_map::MapDocument;

const MAIN: &str = r"D:\spellforce_reconstruction\Rust";
const SAVES: [&str; 4] = [
    "Grarg~000_Greyfell start.sav",
    "Grarg~000_Greyfell levelup.sav",
    "Grarg~000_Greyfell.sav",
    "Grarg~AUTOSAVE.sav",
];

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

struct Env {
    corpus: PathBuf,
    jobs: JobTable,
    database: sf_data::Database,
    footprints: FootprintCatalog,
    units: UnitCatalog,
}

fn env() -> Option<Env> {
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_or(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let cff = install.join("data").join("GameData.cff");
    if !install.join("pak").is_dir() || !cff.is_file() || !corpus.is_dir() {
        return None;
    }
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in &paks {
        vfs.add_pak("", pak).unwrap();
    }
    let bytes = vfs.read_virtual("data/jobdata.des").expect("JobData.des");
    let jobs = JobTable::from_des(&DesDocument::parse(&bytes).unwrap()).unwrap();
    let database = sf_data::Database::load(&cff).unwrap();
    let footprints = FootprintCatalog::from_database(&database);
    let units = UnitCatalog::from_database(&database);
    Some(Env {
        corpus,
        jobs,
        database,
        footprints,
        units,
    })
}

fn saves_dir() -> PathBuf {
    let local = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rig/saves/T-001");
    if local.exists() {
        local
    } else {
        Path::new(MAIN).join("target/rig/saves/T-001")
    }
}

impl Env {
    fn load(&self, bytes: &[u8]) -> (World, SaveSession) {
        let corpus = self.corpus.clone();
        let read_map = move |p: &str| std::fs::read(corpus.join(p.replace('\\', "/"))).ok();
        let ctx = LoadContext {
            jobs: self.jobs.clone(),
            footprints: Some(&self.footprints),
            map_bytes: &read_map,
        };
        load(bytes, &ctx).unwrap()
    }
}

fn t001(name: &str) -> Option<Vec<u8>> {
    std::fs::read(saves_dir().join(name)).ok()
}

/// The human rows of every item page of a save's DB, `page -> [(slot, item, count)]`.
fn db_pages(bytes: &[u8]) -> BTreeMap<u8, Vec<(u16, u16, u16)>> {
    let save = sf_save::SaveFile::parse(bytes).unwrap();
    let db = save.dump("DB.sav").unwrap();
    let mut out = BTreeMap::new();
    for t in &PAGES {
        let Some(c) = db.chunk(t.chunk, t.slot) else {
            continue;
        };
        let rows: Vec<_> = decode_rows(&c.payload)
            .unwrap()
            .into_iter()
            .filter(|r| r.player == 100)
            .map(|r| (r.slot, r.item, r.count))
            .collect();
        if !rows.is_empty() {
            out.insert(t.page, rows);
        }
    }
    out
}

fn hero_copper(bytes: &[u8]) -> u32 {
    let save = sf_save::SaveFile::parse(bytes).unwrap();
    let db = save.dump("DB.sav").unwrap();
    lootsave::purse_of(&db.chunk(0x07D0, 0).unwrap().payload).unwrap()
}

/// The world's hero inventory laid out on pages.
fn world_pages(world: &World) -> BTreeMap<u8, Vec<(u16, u16, u16)>> {
    let inv = world
        .loot
        .inventories()
        .find(|(o, _)| *o == HERO_OWNER)
        .map(|(_, i)| i);
    lootsave::place_items(&BTreeMap::new(), inv, &lootsave::world_page_of(world))
}

#[test]
fn the_t001_saves_give_the_hero_inventory_and_purse_and_resave_exactly() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let items: BTreeMap<u16, (u8, u8)> = env
        .database
        .table(2003)
        .unwrap()
        .iter()
        .filter_map(|r| Some((r.u16("ItemID")?, (r.u8("ItemType1")?, r.u8("ItemType2")?))))
        .collect();
    let mut seen = 0;
    for name in SAVES {
        let Some(bytes) = t001(name) else {
            println!("skip {name}: absent");
            continue;
        };
        seen += 1;
        let (world, session) = env.load(&bytes);
        assert!(session.loot().is_active());
        assert_eq!(session.loot().platform(), Some(63));
        assert_eq!(
            session.save(&world).unwrap(),
            bytes,
            "{name} resaves exactly"
        );

        // Every item row lies on the page its category gives.
        let pages = db_pages(&bytes);
        for (page, rows) in &pages {
            for (_, item, _) in rows {
                let (k1, k2) = items[item];
                assert_eq!(
                    sf_game::loot::item_page(k1, k2),
                    *page,
                    "{name}: item {item}"
                );
            }
        }
        // The world holds what the save holds.
        assert_eq!(world_pages(&world), pages, "{name}");
        assert_eq!(world.loot.copper(HERO_OWNER), hero_copper(&bytes), "{name}");
        let listing: Vec<String> = pages
            .iter()
            .flat_map(|(p, rows)| {
                rows.iter()
                    .map(move |(s, i, c)| format!("p{p:02X}/{s}={i}x{c}"))
            })
            .collect();
        println!(
            "{name}: copper {} items {}",
            world.loot.copper(HERO_OWNER),
            listing.join(" ")
        );
    }
    if seen == 0 {
        println!("skip: no T-001 saves");
    }
}

#[test]
fn changed_loot_saves_and_reloads_equal() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Some(bytes) = t001("Grarg~000_Greyfell levelup.sav") else {
        println!("skip: the levelup save is absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    world.loot.catalog = Some(LootCatalog::from_database(&env.database));
    let corpse = world.figures().next().map(|(i, _)| i).unwrap();

    // A kill: coins into the purse, items on a corpse, then the hero takes one thing.
    let before = world.loot.copper(HERO_OWNER);
    world.loot.set_copper(HERO_OWNER, before + 345);
    world.loot.set_corpse_items(corpse, vec![678, 1270, 280]);
    let mut inv = world
        .loot
        .inventories()
        .find(|(o, _)| *o == HERO_OWNER)
        .map(|(_, i)| i.clone())
        .unwrap_or_default();
    inv.add(1272, 1, false);
    world.loot.set_inventory(HERO_OWNER, inv);

    let saved = session.save(&world).unwrap();
    assert_ne!(saved, bytes);
    let (again, session2) = env.load(&saved);
    assert_eq!(again.loot.copper(HERO_OWNER), before + 345);
    assert_eq!(again.loot.corpse_items(corpse), &[678, 1270, 280]);
    assert_eq!(world_pages(&again), {
        let mut w = world;
        w.loot.catalog = Some(LootCatalog::from_database(&env.database));
        world_pages(&w)
    });
    // The new item sits on the page its category gives, the old ones are where they were.
    let page = sf_game::loot::item_page(
        env.database
            .table(2003)
            .unwrap()
            .iter()
            .find(|r| r.u16("ItemID") == Some(1272))
            .and_then(|r| Some((r.u8("ItemType1")?, r.u8("ItemType2")?)))
            .unwrap()
            .0,
        env.database
            .table(2003)
            .unwrap()
            .iter()
            .find(|r| r.u16("ItemID") == Some(1272))
            .and_then(|r| r.u8("ItemType2"))
            .unwrap(),
    );
    let pages = db_pages(&saved);
    assert!(pages[&page].iter().any(|(_, i, _)| *i == 1272));
    // The reload resaves to the same file, and the rest of the file is untouched: a store with
    // the corpse in it, chests and other maps' entries kept.
    assert_eq!(session2.save(&again).unwrap(), saved);
    let store = |b: &[u8]| {
        let s = sf_save::SaveFile::parse(b).unwrap();
        let db = s.dump("DB.sav").unwrap();
        lootsave::decode_store(&db.chunk(0x080C, 0).unwrap().payload).unwrap()
    };
    let (old, new) = (store(&bytes), store(&saved));
    assert_eq!(new.len(), old.len() + 1);
    assert!(new
        .iter()
        .any(|e| e.kind == lootsave::KIND_FIGURE && e.target == corpse && e.map == 63));
    let sorted = new
        .windows(2)
        .all(|w| (w[0].map, w[0].kind, w[0].target) <= (w[1].map, w[1].kind, w[1].target));
    assert!(sorted, "the store stays in key order");
    // Emptying the corpse again brings the store back.
    let (mut empty, s3) = env.load(&saved);
    empty.loot.set_corpse_items(corpse, Vec::new());
    assert_eq!(store(&s3.save(&empty).unwrap()), old);
}

#[test]
fn every_retail_store_decodes_and_reencodes() {
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let mut files = vec![];
    for sub in ["save/campaign3", "save/CHAR"] {
        if let Ok(rd) = std::fs::read_dir(install.join(sub)) {
            files.extend(rd.filter_map(|e| e.ok().map(|e| e.path())));
        }
    }
    for name in SAVES {
        files.push(saves_dir().join(name));
    }
    let mut checked = 0;
    for f in files {
        if f.extension().is_none_or(|e| e != "sav") {
            continue;
        }
        let Ok(bytes) = std::fs::read(&f) else {
            continue;
        };
        let Ok(save) = sf_save::SaveFile::parse(&bytes) else {
            continue;
        };
        let Ok(db) = save.dump("DB.sav") else {
            continue;
        };
        let Some(c) = db.chunk(0x080C, 0) else {
            continue;
        };
        let entries = lootsave::decode_store(&c.payload).unwrap();
        assert_eq!(
            lootsave::encode_store(&entries),
            c.payload,
            "{}",
            f.display()
        );
        assert!(
            entries
                .windows(2)
                .all(|w| (w[0].map, w[0].kind, w[0].target) <= (w[1].map, w[1].kind, w[1].target)),
            "{}: key order",
            f.display()
        );
        let figures: Vec<_> = entries
            .iter()
            .filter(|e| e.kind == lootsave::KIND_FIGURE)
            .collect();
        println!(
            "{}: {} entries, {} on figures {:?}",
            f.display(),
            entries.len(),
            figures.len(),
            figures.iter().take(4).collect::<Vec<_>>()
        );
        assert!(entries
            .iter()
            .all(|e| e.kind == lootsave::KIND_OBJECT || e.kind == lootsave::KIND_FIGURE));
        checked += 1;
    }
    println!("{checked} stores");
}

#[test]
fn a_fresh_save_carries_loot_purse_and_items() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let doc = MapDocument::load(&env.corpus.join("map/Campaign/000_Greyfell.map")).unwrap();
    let grid = MapGrid::from_map_with(&doc, Some(&env.footprints)).unwrap();
    let mut world = World::new(grid, env.jobs.clone());
    world.populate_from_map(&doc, &env.units);
    let start = doc.views.start_points.first().unwrap();
    let hero = world
        .spawn_figure(0, Cell::new(start.w0, start.w1), 1)
        .unwrap();
    world.loot.catalog = Some(LootCatalog::from_database(&env.database));
    let corpse = world
        .figures()
        .map(|(i, _)| i)
        .find(|i| *i != hero)
        .unwrap();
    world.loot.set_copper(HERO_OWNER, 4_321);
    world.loot.set_corpse_items(corpse, vec![678, 9]);
    let mut inv = sf_game::Inventory::default();
    inv.add(678, 1, false);
    inv.add(1272, 1, false);
    world.loot.set_inventory(HERO_OWNER, inv);

    let spec = FreshSpec {
        player: "Grarg".into(),
        map_path: retail_map_path(Path::new("x/map/Campaign/000_Greyfell.map")),
        label: "QUICKSAVE".into(),
        timestamp: 1,
        avatar: Some(hero),
    };
    let bytes = build_save(
        &FreshInputs {
            world: &world,
            doc: &doc,
            database: Some(&env.database),
            spec: &spec,
        },
        &Overrides::default(),
    )
    .unwrap();
    assert_eq!(hero_copper(&bytes), 4_321);
    let (mut loaded, session) = env.load(&bytes);
    loaded.loot.catalog = world.loot.catalog.clone();
    assert_eq!(loaded.loot.copper(HERO_OWNER), 4_321);
    assert_eq!(loaded.loot.corpse_items(corpse), &[678, 9]);
    // A hero the world holds an inventory of keeps exactly that (SAVE-01-T14, pt-grey F1: the
    // Greyfell start kit was laid over it, so a spell scroll the hero never had appeared and the
    // items moved pages). The kit stands only for a hero with no inventory at all.
    let held: Vec<u16> = loaded
        .loot
        .inventories()
        .find(|(o, _)| *o == HERO_OWNER)
        .unwrap()
        .1
        .entries
        .iter()
        .map(|e| e.item)
        .collect();
    let mut sorted = held.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        vec![678u16, 1272],
        "the world's items and nothing else"
    );
    assert_eq!(session.save(&loaded).unwrap(), bytes);
}

/// The store's entries of a save's DB.
fn store_of(bytes: &[u8]) -> Vec<lootsave::StoreEntry> {
    let save = sf_save::SaveFile::parse(bytes).unwrap();
    let db = save.dump("DB.sav").unwrap();
    lootsave::decode_store(&db.chunk(0x080C, 0).unwrap().payload).unwrap()
}

/// Every rolled chest of a world, in handle order.
fn chests_of(world: &World) -> Vec<(u16, Vec<u16>)> {
    world.loot.chests().map(|(h, i)| (h, i.to_vec())).collect()
}

#[test]
fn the_chests_of_a_save_load_as_the_store_has_them() {
    let Some(env) = env() else { return };
    let (Some(start), Some(levelup)) = (t001(SAVES[0]), t001(SAVES[1])) else {
        return;
    };
    // The start save holds chest 887 with its four items; the levelup save has it emptied.
    let (world, _) = env.load(&start);
    // The avatar-type word (SAVE-01-63, rules174) is read from the hero block's +0xD2.
    let parsed = sf_save::SaveFile::parse(&start).unwrap();
    let db = parsed.dump("DB.sav").unwrap();
    let block = &db.chunk(lootsave::HERO_CHUNK, 0).unwrap().payload;
    let word = i16::from_le_bytes([
        block[lootsave::AVATAR_TYPE_OFFSET],
        block[lootsave::AVATAR_TYPE_OFFSET + 1],
    ]);
    assert_eq!(world.avatar_type, word, "the loaded world carries +0xD2");
    let chest = store_of(&start)
        .into_iter()
        .find(|e| e.kind == lootsave::KIND_OBJECT && e.target == 887)
        .expect("the start save has an entry for chest 887");
    assert_eq!(chest.item_list().len(), 4);
    assert_eq!(
        world.loot.chest_items(887),
        Some(chest.item_list().as_slice())
    );
    let (levelup_world, _) = env.load(&levelup);
    assert_eq!(levelup_world.loot.chest_items(887), Some(&[][..]));
    // LOOT-01-10: the original's own rows - every placed chest carries the loot mark, a looted
    // one lost it.
    let marks = |w: &World| -> Vec<u16> {
        w.loot
            .chests()
            .map(|(h, _)| h)
            .filter(|h| w.loot.chest_marked(*h))
            .collect()
    };
    assert_eq!(marks(&world).len(), 7);
    // The level-up save has two looted chests, 887 and 1615, and exactly those are unmarked.
    assert_eq!(marks(&levelup_world), [1565, 1566, 1618, 1713, 1714]);
    // Every chest of the store is rolled; a handle the store does not hold is not.
    assert_eq!(world.loot.chest_items(0), None);
    assert_eq!(chests_of(&world).len(), 7);
}

#[test]
fn chest_state_saves_and_reloads_equal() {
    let Some(env) = env() else { return };
    let Some(start) = t001(SAVES[0]) else {
        return;
    };
    let (mut world, session) = env.load(&start);
    let before = chests_of(&world);
    // An unchanged load resaves to the same file.
    assert_eq!(session.save(&world).unwrap(), start);
    // Emptying chest 887 keeps its entry, with no items.
    world.loot.empty_chest(887);
    let emptied = session.save(&world).unwrap();
    let entry = store_of(&emptied)
        .into_iter()
        .find(|e| e.kind == lootsave::KIND_OBJECT && e.target == 887)
        .expect("the emptied chest keeps its entry");
    assert!(entry.item_list().is_empty());
    // Reloading keeps the state of every chest, and the resave is the same file.
    let (again, session2) = env.load(&emptied);
    let mut expected = before;
    for (handle, items) in &mut expected {
        if *handle == 887 {
            items.clear();
        }
    }
    assert_eq!(chests_of(&again), expected);
    assert!(!again.loot.chest_marked(887), "the mark went with the loot");
    assert_eq!(session2.save(&again).unwrap(), emptied);
}

/// FIG-STAT-T6: the hero's level, experience, points, abilities and kill counters load from the
/// levelup save, change in the world (an award that levels up, a spent point) and come back after
/// a save and a reload.
#[test]
fn the_heros_experience_saves_and_reloads_equal() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Some(bytes) = t001("Grarg~000_Greyfell levelup.sav") else {
        println!("skip: the levelup save is absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    world.xp.catalog = Some(std::sync::Arc::new(
        sf_game::experience::XpCatalog::from_database(&env.database),
    ));
    let p = world.xp.hero(HERO_OWNER).unwrap();
    assert_eq!(
        (p.level, p.xp, p.stat_points, p.ability_points),
        (2, 35, 5, 2)
    );
    assert_eq!(world.xp.kills_of(HERO_OWNER, 750), 7);
    // Unchanged state resaves to the source file.
    assert_eq!(session.save(&world).unwrap(), bytes);
    // 165 total experience is level 3: points 10 / 4, the figure's level follows.
    world.award_xp(HERO_OWNER, 130);
    let p = world.xp.hero(HERO_OWNER).unwrap();
    assert_eq!(
        (p.level, p.xp, p.stat_points, p.ability_points),
        (3, 165, 10, 4)
    );
    // The black-mage school's condition (chunk 2062, level 2: intelligence 26 and wisdom 26) must
    // be met: the hero's intelligence is 25, so spend the point there, then train the ability.
    assert!(world.spend_stat_point(HERO_OWNER, sf_game::AttributeId::Intelligence));
    assert!(world.spend_ability_point(HERO_OWNER, 0));
    let saved = session.save(&world).unwrap();
    assert_ne!(saved, bytes);
    let (again, session2) = env.load(&saved);
    let q = again.xp.hero(HERO_OWNER).unwrap();
    assert_eq!(
        (q.level, q.xp, q.stat_points, q.ability_points),
        (3, 165, 9, 3)
    );
    assert_eq!(
        again.xp.abilities(HERO_OWNER),
        world.xp.abilities(HERO_OWNER)
    );
    assert_eq!(session2.save(&again).unwrap(), saved);
    let save = sf_save::SaveFile::parse(&saved).unwrap();
    let db = save.dump("DB.sav").unwrap();
    let block = &db.chunk(0x07D0, 0).unwrap().payload;
    assert_eq!(block[4], 3);
}

/// ITEM-01-4: the merchants' goods are a chunk of the player database; every retail one decodes
/// and re-encodes to its own bytes, a loaded world holds them, and an unchanged world resaves the
/// source.
#[test]
fn the_merchants_goods_load_and_resave_exactly() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut seen = 0;
    for name in SAVES {
        let Some(bytes) = t001(name) else {
            continue;
        };
        seen += 1;
        let save = sf_save::SaveFile::parse(&bytes).unwrap();
        let db = save.dump("DB.sav").unwrap();
        let chunk = db.chunk(lootsave::GOODS_CHUNK, 0).unwrap();
        let goods = lootsave::decode_goods(&chunk.payload).unwrap();
        assert_eq!(lootsave::encode_goods(&goods), chunk.payload, "{name}");
        let (world, session) = env.load(&bytes);
        assert_eq!(world.trade.all_goods(), &goods, "{name}");
        assert_eq!(session.save(&world).unwrap(), bytes, "{name}");
        // The save's goods are the table's: a campaign start has not traded.
        let table = sf_game::TradeCatalog::from_database(&env.database);
        if name.contains("start") {
            assert_eq!(table.initial_goods(), &goods);
        }
    }
    if seen == 0 {
        println!("skip: no T-001 saves");
    }
}

/// A purchase and a sale change the goods, the purse and the backpack; save and reload keep all
/// three (ITEM-01-4).
#[test]
fn a_trade_survives_save_and_reload() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Some(bytes) = t001("Grarg~000_Greyfell levelup.sav") else {
        println!("skip: the levelup save is absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let catalog = std::sync::Arc::new(sf_game::TradeCatalog::from_database(&env.database));
    world.trade.install(catalog.clone());
    world.loot.catalog = Some(LootCatalog::from_database(&env.database));
    let hero = world.avatar().unwrap();
    // Merchant 16 (unit 928) holds scroll 1443 once.
    let merchant = 16;
    let held = world.trade.count(merchant, 1443);
    assert!(held >= 1, "the save holds the merchant's goods");
    world.loot.set_copper(HERO_OWNER, 100_000);
    let bought = world.trade_buy(hero, merchant, 1443, 1).unwrap();
    assert!(bought.total > 0);
    // Sell the first thing in the backpack back.
    let sold = world.trade_sell(hero, merchant, 0, 1).unwrap();
    let sold_item = sold.item;
    let copper = world.loot.copper(HERO_OWNER);
    let goods = world.trade.all_goods().clone();
    assert_eq!(world.trade.count(merchant, 1443), held - 1);

    let saved = session.save(&world).unwrap();
    assert_ne!(saved, bytes);
    let (again, session2) = env.load(&saved);
    assert_eq!(again.trade.all_goods(), &goods);
    assert_eq!(again.loot.copper(HERO_OWNER), copper);
    assert!(again.trade.count(merchant, sold_item) >= 1);
    assert_eq!(
        session2.save(&again).unwrap(),
        saved,
        "the reload resaves equal"
    );
    // Other chunks of the player database are untouched by the goods edit.
    let goods_chunk = |b: &[u8]| {
        let s = sf_save::SaveFile::parse(b).unwrap();
        let db = s.dump("DB.sav").unwrap();
        lootsave::decode_goods(&db.chunk(lootsave::GOODS_CHUNK, 0).unwrap().payload).unwrap()
    };
    assert_eq!(goods_chunk(&saved), goods);
    assert_ne!(goods_chunk(&bytes), goods);
}

/// SAVE-01-65: the character save of a running game holds the avatar as he stands -
/// level, base stats, experience, free points, abilities, purse, what he wears and every item
/// row of the player database - in the file shape of a retail one.
#[test]
fn the_character_save_holds_the_hero_as_he_stands() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Some(bytes) = t001("Grarg~000_Greyfell levelup.sav") else {
        println!("skip: the levelup save is absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    world.loot.catalog = Some(LootCatalog::from_database(&env.database));
    world.heroes.catalog = Some(Arc::new(sf_game::heroes::HeroCatalog::from_database(
        &env.database,
    )));
    let hero = world.avatar().unwrap();
    world.loot.set_copper(HERO_OWNER, 54_321);
    world
        .figure_mut(hero)
        .unwrap()
        .stats
        .get_mut(sf_game::AttributeId::Wisdom)
        .base += 3;
    let saved = session.save(&world).unwrap();
    let file = sf_gamesave::charbook::character_save(&saved, &world, hero, "KIT", r"C:\c.sav", 77)
        .unwrap();

    let parsed = sf_save::SaveFile::parse(&file).unwrap();
    assert_eq!(parsed.kind, sf_save::SaveKind::Char);
    assert_eq!((parsed.header.x, parsed.header.y), (1, 0xA1));
    let shape: Vec<_> = parsed
        .chunks
        .iter()
        .map(|c| (c.base_id, c.version, c.flags))
        .collect();
    assert_eq!(shape, [(0x1B59, 8, 1), (0x1B5A, 1, 1)]);
    assert_eq!(parsed.chunks[1].payload, 0u32.to_le_bytes());
    let cs = parsed.char_save().unwrap();
    assert_eq!(
        (cs.name.as_str(), cs.path.as_str(), cs.timestamp),
        ("KIT", r"C:\c.sav", 77)
    );
    assert_eq!(
        (cs.word_zero, cs.word_one, cs.word_two, cs.byte_zero),
        (0, 1, 0, 0)
    );
    assert_eq!(cs.offsets.trailing, 0);

    let figure = world.figure(hero).unwrap();
    let progress = world.xp.hero(HERO_OWNER).unwrap();
    assert_eq!(cs.hero.level, figure.level);
    assert_eq!(cs.hero.name, "Grarg");
    assert_eq!(
        cs.hero.base_stats[6],
        figure.stats.get(sf_game::AttributeId::Wisdom).base
    );
    assert_eq!(cs.hero.xp, progress.xp);
    assert_eq!(u16::from(cs.hero.stat_points), progress.stat_points);
    assert_eq!(
        cs.hero.gold * 10_000 + cs.hero.silver * 100 + cs.hero.copper,
        54_321
    );
    assert_eq!(
        cs.hero.ability_slots.to_vec(),
        world.xp.abilities(HERO_OWNER).unwrap().to_vec()
    );

    // The records: `{kind, 0, position, item, count, tail, 0}`; the worn ones are the figure's
    // equipment, the page ones the database's rows.
    assert!(cs.items.iter().all(|r| r.bytes[1] == 0 && r.bytes[9] == 0));
    let of_kind = |kind: u8| -> Vec<(u16, u16, u16)> {
        cs.items
            .iter()
            .filter(|r| r.bytes[0] == kind)
            .map(|r| (r.lane(1).unwrap(), r.lane(2).unwrap(), r.lane(3).unwrap()))
            .collect()
    };
    let worn: Vec<(u16, u16, u16)> = (0u16..)
        .zip(figure.equipment)
        .filter(|(_, item)| *item != 0)
        .map(|(slot, item)| (slot, item, 1))
        .collect();
    assert!(!worn.is_empty());
    assert_eq!(of_kind(2), worn);
    let pages = db_pages(&saved);
    assert!(!pages.is_empty());
    for (page, rows) in &pages {
        assert_eq!(&of_kind(*page), rows, "page {page:#x}");
    }

    // The board pages (0x7E3, slots 1..=7): the map save's database holds the board item, the
    // character save its rune. The sim's packer 0x006251C0 converts an item of type 3 through
    // the client's `+0xD4` (table 2013) and the import's `+0xD0` turns it back, so a file that
    // held the board item would be refused by the import's `type == 2` test.
    let Some(catalog) = world.heroes.catalog.clone() else {
        panic!("the hero catalog is installed");
    };
    let db = sf_save::SaveFile::parse(&saved).unwrap();
    let db = db.dump("DB.sav").unwrap();
    let mut board_rows = 0usize;
    for slot in 1..=7u16 {
        let Some(c) = db.chunk(0x07E3, slot) else {
            continue;
        };
        let kind = sf_gamesave::herosave::board_page(slot).unwrap();
        let held: Vec<u16> = of_kind(kind).into_iter().map(|(_, item, _)| item).collect();
        for row in lootsave::decode_rows(&c.payload).unwrap() {
            if row.player != sf_gamesave::dbpages::HUMAN_PLAYER || row.item == 0 {
                continue;
            }
            board_rows += 1;
            let rune = catalog.rune_of(row.item).unwrap_or(row.item);
            assert!(
                held.contains(&rune),
                "slot {slot}: the file holds rune {rune} for board item {}",
                row.item
            );
        }
    }
    assert!(board_rows > 0, "the levelup save has a rune on the board");
    for rec in &cs.items {
        if (0x11..=0x17).contains(&rec.bytes[0]) {
            if let Some(id) = rec.item_id() {
                assert!(
                    catalog.rune_of(id).is_none(),
                    "board record {id} holds a board item, not its rune"
                );
            }
        }
    }
}

/// SAVE-01-63: page `0x817` of every retail map save at hand is the index of the
/// human player by the last word of its hero block - the derivation the fresh save uses - and a
/// loaded save's resave keeps it.
#[test]
fn the_817_page_is_the_player_index_by_the_hero_blocks_last_word() {
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let mut files: Vec<PathBuf> = SAVES.iter().map(|n| saves_dir().join(n)).collect();
    if let Ok(read) = std::fs::read_dir(install.join("save").join("campaign3")) {
        files.extend(read.flatten().map(|e| e.path()));
    }
    let mut words = std::collections::BTreeSet::new();
    for path in files {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let save = sf_save::SaveFile::parse(&bytes).unwrap();
        let db = save.dump("DB.sav").unwrap();
        let hero = &db.chunk(0x07D0, 0).unwrap().payload;
        let page = &db
            .chunk(sf_gamesave::dbpages::INDEX_CHUNK, 0)
            .unwrap()
            .payload;
        assert_eq!(
            Some(page),
            sf_gamesave::dbpages::hero_index_page(hero).as_ref(),
            "{}",
            path.display()
        );
        words.insert(hero[sf_gamesave::dbpages::INDEX_WORD]);
    }
    if words.is_empty() {
        println!("skip: no retail map save at hand");
        return;
    }
    println!("block words seen: {words:?}");
}

/// RESTORE-02-28: the `restored-wares` mod's items (ids 30000+) in a backpack and in
/// a merchant's goods survive a save written, loaded and written again **without** the mod: the
/// loader keeps every id it does not know.
#[test]
fn restored_item_ids_survive_a_save_and_load_without_the_mod() {
    const RESTORED_SCROLL: u16 = 30002;
    const MERCHANT: u16 = 10;
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let doc = MapDocument::load(&env.corpus.join("map/Campaign/000_Greyfell.map")).unwrap();
    let grid = MapGrid::from_map_with(&doc, Some(&env.footprints)).unwrap();
    let mut world = World::new(grid, env.jobs.clone());
    world.populate_from_map(&doc, &env.units);
    let start = doc.views.start_points.first().unwrap();
    let hero = world
        .spawn_figure(0, Cell::new(start.w0, start.w1), 1)
        .unwrap();
    world.loot.catalog = Some(LootCatalog::from_database(&env.database));
    let mut goods: BTreeMap<u16, BTreeMap<u16, u16>> = BTreeMap::new();
    goods
        .entry(MERCHANT)
        .or_default()
        .insert(RESTORED_SCROLL, 1);
    goods.entry(MERCHANT).or_default().insert(678, 2);
    // The shell installs the merchants' tables with every game.
    world.trade.install(std::sync::Arc::new(
        sf_game::trade::TradeCatalog::from_database(&env.database),
    ));
    world.trade.set_goods(goods.clone());
    let mut inv = sf_game::Inventory::default();
    inv.add(678, 1, false);
    inv.add(RESTORED_SCROLL, 1, false);
    world.loot.set_inventory(HERO_OWNER, inv);
    let spec = FreshSpec {
        player: "Grarg".into(),
        map_path: retail_map_path(Path::new("x/map/Campaign/000_Greyfell.map")),
        label: "QUICKSAVE".into(),
        timestamp: 1,
        avatar: Some(hero),
    };
    let bytes = build_save(
        &FreshInputs {
            world: &world,
            doc: &doc,
            database: Some(&env.database),
            spec: &spec,
        },
        &Overrides::default(),
    )
    .unwrap();
    let (mut loaded, session) = env.load(&bytes);
    loaded.loot.catalog = world.loot.catalog.clone();
    let held: Vec<u16> = loaded
        .loot
        .inventories()
        .find(|(o, _)| *o == HERO_OWNER)
        .unwrap()
        .1
        .entries
        .iter()
        .map(|e| e.item)
        .collect();
    assert!(held.contains(&RESTORED_SCROLL), "{held:?}");
    assert_eq!(
        loaded.trade.all_goods().get(&MERCHANT),
        goods.get(&MERCHANT)
    );
    assert_eq!(session.save(&loaded).unwrap(), bytes, "nothing is dropped");
}
