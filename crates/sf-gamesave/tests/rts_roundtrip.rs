// SPDX-License-Identifier: GPL-3.0-or-later
//! What a save of a built base keeps (SAVE-01, RTS-01-14): the goods, the upgrade levels and the
//! production-worker counters of the players' records survive a load.
//!
//! Corpus tests: they skip when the install, the unpacked tree or the playtest save is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_assets::DesDocument;
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::{JobTable, World};
use sf_gamesave::fresh::{
    build_save_with_dumps, retail_map_path, FreshInputs, FreshSpec, Overrides,
};
use sf_gamesave::{load, LoadContext, SaveSession};

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

struct Env {
    corpus: PathBuf,
    jobs: JobTable,
    footprints: Arc<FootprintCatalog>,
    rts: Arc<RtsCatalog>,
    database: sf_data::Database,
    units: Arc<sf_game::units::UnitCatalog>,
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
    let db = sf_data::Database::load(&cff).unwrap();
    Some(Env {
        corpus,
        jobs,
        footprints: Arc::new(FootprintCatalog::from_database(&db)),
        rts: Arc::new(RtsCatalog::from_database(&db)),
        units: Arc::new(sf_game::units::UnitCatalog::from_database(&db)),
        database: db,
    })
}

impl Env {
    /// The world a map starts as (the app's own build: grid, placements, RTS state, figures).
    fn world(&self, map: &std::path::Path, platform: u32) -> (World, sf_map::MapDocument) {
        let doc = sf_map::MapDocument::load(map).unwrap();
        let grid = sf_game::MapGrid::from_map_with(&doc, Some(&*self.footprints)).unwrap();
        let mut world = World::new(grid, self.jobs.clone());
        world.platform = platform;
        world.place_campaign_objects(&doc);
        world.set_weather_roulette(
            doc.views
                .byte_list
                .as_ref()
                .map(|b| b.values.clone())
                .unwrap_or_default(),
        );
        world.loot.catalog = Some(sf_game::LootCatalog::from_database(&self.database));
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        world.init_rts(&doc, Some(self.rts.clone()), Some(self.footprints.clone()));
        world.units = Some(self.units.clone());
        world.populate_from_map(&doc, &self.units);
        (world, doc)
    }

    fn load(&self, bytes: &[u8]) -> (World, SaveSession) {
        let corpus = self.corpus.clone();
        let read_map = move |path: &str| {
            let rel = path.replace('\\', "/");
            std::fs::read(corpus.join(rel)).ok()
        };
        let ctx = LoadContext {
            jobs: self.jobs.clone(),
            footprints: Some(&self.footprints),
            map_bytes: &read_map,
        };
        let (mut world, session) = load(bytes, &ctx).unwrap();
        let rel = session.map_path().replace('\\', "/");
        let doc = sf_map::MapDocument::load(&self.corpus.join(rel)).unwrap();
        world.init_rts(&doc, Some(self.rts.clone()), Some(self.footprints.clone()));
        session.apply_rts(&mut world).unwrap();
        (world, session)
    }
}

fn playtest(name: &str) -> Option<Vec<u8>> {
    std::fs::read(PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\playtest").join(name))
        .ok()
}

/// The part of a world's RTS state a save is meant to carry for the players' records.
#[derive(Debug, PartialEq)]
struct PlayerState {
    stock: std::collections::BTreeMap<u16, sf_game::rts::goods::Stock>,
    upgrades: std::collections::BTreeMap<u16, std::collections::BTreeMap<u16, u8>>,
    producers: std::collections::BTreeMap<(u16, u8, u8), u8>,
    power: std::collections::BTreeMap<u16, (u32, u32)>,
}

fn player_state(world: &World) -> PlayerState {
    PlayerState {
        stock: world.rts.stocks.players.clone(),
        upgrades: world.rts.upgrades.clone(),
        producers: world.rts.production_workers.clone(),
        power: world.rts.power.clone(),
    }
}

/// A world of `map` after some play in a built base: goods, upgrades, producers, power.
fn played(env: &Env, map: &str, platform: u32) -> Option<(World, sf_map::MapDocument, PathBuf)> {
    let path = env.corpus.join(map);
    if !path.is_file() {
        return None;
    }
    let (mut world, doc) = env.world(&path, platform);
    let s = world.rts.stocks.get_mut(1);
    s.add(0, sf_game::rts::good::IRON, 790);
    s.add(0, sf_game::rts::good::FOOD, 47);
    s.add(0, sf_game::rts::good::STONE, 475);
    s.add(0, sf_game::rts::good::WOOD, 655);
    world
        .rts
        .upgrades
        .insert(1, [(1u16, 1u8), (2, 1), (43, 0)].into());
    world.rts.production_workers.insert((1, 0, 1), 2);
    world.rts.production_workers.insert((1, 0, 2), 1);
    world.rts.power.insert(1, (4321, 10_000));
    Some((world, doc, path))
}

fn fresh_bytes(
    env: &Env,
    world: &World,
    doc: &sf_map::MapDocument,
    map: &std::path::Path,
    name: &str,
) -> Vec<u8> {
    let spec = FreshSpec {
        player: name.into(),
        map_path: retail_map_path(map),
        label: "tutorial".into(),
        timestamp: 1_000_000_000,
        avatar: None,
    };
    let inputs = FreshInputs {
        world,
        doc,
        database: Some(&env.database),
        spec: &spec,
    };
    build_save_with_dumps(&inputs, &Overrides::default(), &[]).unwrap()
}

fn reload(env: &Env, bytes: &[u8], doc: &sf_map::MapDocument) -> (World, sf_gamesave::SaveSession) {
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs: env.jobs.clone(),
        footprints: Some(&env.footprints),
        map_bytes: &read_map,
    };
    let (mut loaded, session) = sf_gamesave::load(bytes, &ctx).unwrap();
    loaded.init_rts(doc, Some(env.rts.clone()), Some(env.footprints.clone()));
    session.apply_rts(&mut loaded).unwrap();
    (loaded, session)
}

/// SAVE-01-T11: the window save's writer (the fresh builder) and the quicksave's (a loaded game
/// written back into its source) both keep the goods, the upgrade list, the production counters
/// and the power. The player's name is any length (the old record only parsed at five letters).
#[test]
fn a_built_bases_players_record_survives_both_writers_with_any_name() {
    let Some(env) = env() else { return };
    for (map, platform) in [
        ("map/campaign/tutorial.map", 78),
        ("map/campaign/000_Greyfell.map", 63),
    ] {
        let Some((world, doc, path)) = played(&env, map, platform) else {
            continue;
        };
        let want = player_state(&world);
        for name in ["Lincoln", "OpenForce", "Ann", "Grarg", ""] {
            let bytes = fresh_bytes(&env, &world, &doc, &path, name);
            let (loaded, session) = reload(&env, &bytes, &doc);
            assert_eq!(
                player_state(&loaded),
                want,
                "{map} fresh writer, name {name:?}"
            );
            // The quicksave path: the loaded game written back into its source.
            let again = session.save_with_state(&loaded, None, &[]).unwrap();
            let (twice, _) = reload(&env, &again, &doc);
            assert_eq!(
                player_state(&twice),
                want,
                "{map} session writer, name {name:?}"
            );
        }
    }
}

/// SAVE-01-T11: a save written by the old fresh builder (fixed field offsets, so a name that is
/// not five letters long made the record unreadable) quicksaves again instead of failing with
/// "player record cut short".
#[test]
fn a_save_of_the_old_fixed_record_shape_saves_again() {
    let Some(env) = env() else { return };
    let Some((world, doc, path)) = played(&env, "map/campaign/tutorial.map", 78) else {
        return;
    };
    let want = player_state(&world);
    let good = fresh_bytes(&env, &world, &doc, &path, "Lincoln");
    let (loaded, session) = reload(&env, &good, &doc);
    // Put the old shape in: the 296-byte slot of the old builder, "Lincoln" at +175.
    let mut old = vec![1u8, 0, 1, 0, 1, 0];
    let mut slot = vec![0u8; 296];
    slot[0..4].copy_from_slice(&100u32.to_le_bytes());
    slot[4] = 1;
    slot[175..179].copy_from_slice(&7u32.to_le_bytes());
    for (k, u) in "Lincoln".encode_utf16().enumerate() {
        slot[179 + 2 * k..181 + 2 * k].copy_from_slice(&u.to_le_bytes());
    }
    slot[219] = 4;
    old.extend(slot);
    let patched = sf_gamesave::rtssave::patch_players(&old, &loaded).unwrap();
    let (stocks, power) = sf_gamesave::rtssave::read_players(&patched).unwrap();
    assert_eq!(stocks, want.stock);
    assert_eq!(power, want.power);
    let _ = session;
}

/// The record a new game starts with is the retail start save's, byte for byte.
#[test]
fn the_new_player_record_is_the_retail_start_record() {
    let Some(env) = env() else { return };
    let Ok(bytes) = std::fs::read(
        PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001")
            .join("Grarg~000_Greyfell start.sav"),
    ) else {
        return;
    };
    let (_world, session) = env.load(&bytes);
    let dump = session.source().dump(session.dump_name()).unwrap();
    let c = dump.chunk(0x15, 0).unwrap();
    let avatar = u16::from_le_bytes([c.payload[179], c.payload[180]]);
    let start = u16::from_le_bytes([c.payload[277], c.payload[278]]);
    assert_eq!(
        sf_gamesave::rtssave::new_player_chunk(avatar, "Grarg", start),
        c.payload
    );
}

/// SAVE-01-T11 (playtest T6/T7): the playtester's tutorial save, written by the old builder (a
/// 7-letter name in the fixed-offset player record), quicksaves again, and the labelled write
/// stamps its label and level into the save-info chunk.
#[test]
fn the_playtesters_tutorial_save_writes_back_with_its_label() {
    let (Some(env), Some(bytes)) = (env(), playtest(r"pt-tut\mid1.sav")) else {
        return;
    };
    let (world, session) = env.load(&bytes);
    let stamp = sf_gamesave::SaveStamp {
        label: "my save".into(),
        timestamp: 123_456,
        level: 9,
        avatar: None,
    };
    let out = session
        .save_with_info(&world, None, &[], None, Some(&stamp))
        .unwrap();
    let info = sf_save::SaveFile::parse(&out)
        .ok()
        .and_then(|f| f.map_info().cloned())
        .unwrap();
    assert_eq!(info.avatar_level, 9);
    assert_eq!(info.timestamp, 123_456);
    assert_eq!(info.label.text, "my save");
    // And it loads again.
    let (again, _) = env.load(&out);
    assert_eq!(again.tick, world.tick);
}

/// SAVE-01-T13 (playtest T1/T1c): the tip a script put on the screen and the tips behind it are
/// part of the save, so the tutorial's chain (every step of `n3358.lua` also asks
/// `IsInfoTextActive`) goes on after a load. Both writers; a tip that stays, one that waits.
#[test]
fn the_shown_info_text_survives_both_writers() {
    let Some(env) = env() else { return };
    let Some((mut world, doc, path)) = played(&env, "map/campaign/tutorial.map", 78) else {
        return;
    };
    let line = |tag: &str, text: &str, colour, timed| sf_game::InfoLine {
        tag: tag.into(),
        text: text.into(),
        colour,
        timed,
    };
    world.info_text = sf_game::InfoText {
        shown: line("TutInfo159", "Destroy the orc camp.", 30, false),
        timed: false,
        shown_until: 4242,
        next_from: 4200,
        queue: vec![line("TutInfo160", "Loot the chest.", 1, true)],
    };
    let bytes = fresh_bytes(&env, &world, &doc, &path, "Lincoln");
    let (loaded, session) = reload(&env, &bytes, &doc);
    assert_eq!(loaded.info_text, world.info_text, "fresh writer");
    let again = session.save_with_state(&loaded, None, &[]).unwrap();
    let (twice, _) = reload(&env, &again, &doc);
    assert_eq!(twice.info_text, world.info_text, "session writer");
    // A world with no tip writes none, and the playtester's older save (image version 8) has none.
    world.info_text = sf_game::InfoText::default();
    let bytes = fresh_bytes(&env, &world, &doc, &path, "Lincoln");
    let (loaded, _) = reload(&env, &bytes, &doc);
    assert_eq!(loaded.info_text, sf_game::InfoText::default());
    if let Some(old) = playtest(r"pt-tut\mid1.sav") {
        let (loaded, _) = env.load(&old);
        assert_eq!(loaded.info_text, sf_game::InfoText::default());
    }
}

/// A building: index, cell, owner, kind, race, flags, progress, health, workers, limit, level.
type BuildingRow = (u16, u16, u16, u16, u8, u8, u8, u16, u16, u8, u8, u8);
/// A monument: object, owner, timer, exit cell, queue length.
type MonumentRow = (u16, u16, u16, Option<(u16, u16)>, usize);

/// Everything of the RTS part a probe can read, in one comparable value.
#[derive(Debug, PartialEq)]
struct RtsView {
    players: PlayerState,
    banks: std::collections::BTreeMap<u16, u8>,
    army: std::collections::BTreeMap<(u16, u8), u8>,
    buildings: Vec<BuildingRow>,
    monuments: Vec<MonumentRow>,
    info: sf_game::InfoText,
}

fn rts_view(world: &World) -> RtsView {
    RtsView {
        players: player_state(world),
        banks: world.rts.banks.clone(),
        army: world.rts.army_level.clone(),
        buildings: world
            .rts
            .records
            .iter()
            .filter(|(_, r)| r.owner != sf_game::buildings::NO_OWNER)
            .map(|(i, r)| {
                (
                    *i,
                    r.cell.x,
                    r.cell.y,
                    r.owner,
                    r.kind,
                    r.race,
                    r.flags,
                    r.build_up,
                    r.health,
                    r.workers,
                    r.max_workers,
                    r.level,
                )
            })
            .collect(),
        monuments: world
            .rts
            .monuments
            .iter()
            .map(|(o, m)| {
                (
                    *o,
                    m.owner,
                    m.timer,
                    m.exit.map(|c| (c.x, c.y)),
                    m.queue.len(),
                )
            })
            .collect(),
        info: world.info_text.clone(),
    }
}

/// Item 6 of the lane (SAVE-01-T15): save, load and compare everything a probe reads of the RTS
/// part, on the tutorial, Greyfell and an add-on map (Breath of Winter's Mirraw Thur), through the
/// window save's writer and the quicksave's. A base is built by owning the map's first records.
#[test]
fn the_rts_state_of_three_maps_survives_a_save_and_a_load() {
    let Some(env) = env() else { return };
    for (map, platform) in [
        ("map/campaign/tutorial.map", 78),
        ("map/campaign/000_Greyfell.map", 63),
        ("map/campaign2/P101_Mirraw_Thur.map", 101),
    ] {
        let Some((mut world, doc, path)) = played(&env, map, platform) else {
            println!("skip {map}");
            continue;
        };
        let keys: Vec<u16> = world.rts.records.keys().copied().take(4).collect();
        for (n, k) in keys.iter().enumerate() {
            if let Some(r) = world.rts.records.get_mut(k) {
                r.owner = 1;
                r.build_up = r.build_max;
                r.level = 1 + (n as u8 % 2);
                r.workers = 1;
                r.max_workers = 2;
            }
        }
        world.rts.banks.insert(1, 3);
        world.rts.army_level.insert((1, 0), 2);
        let want = rts_view(&world);
        let bytes = fresh_bytes(&env, &world, &doc, &path, "Lincoln");
        let (loaded, session) = reload(&env, &bytes, &doc);
        let got = rts_view(&loaded);
        println!(
            "{map}: {} buildings, {} monuments",
            want.buildings.len(),
            want.monuments.len()
        );
        assert_eq!(got, want, "{map}: fresh writer");
        let again = session.save_with_state(&loaded, None, &[]).unwrap();
        let (twice, _) = reload(&env, &again, &doc);
        assert_eq!(rts_view(&twice), want, "{map}: session writer");
    }
}

/// CAMPAIGN-01-13/-15: a player bound to a stone another clan holds. The stone keeps its holder and
/// stands in both players' monument lists (chunk `0x15` `+0x151`), and the active bind point is the
/// one bound to last (hero block `+0x5D`), here not the last entry of the list. Both writers.
#[test]
fn a_bind_to_another_clans_stone_and_the_active_point_come_back() {
    let Some(env) = env() else { return };
    let Some((mut world, doc, path)) = played(&env, "map/campaign/000_Greyfell.map", 63) else {
        return;
    };
    let me = sf_game::avatar::HERO_OWNER;
    let stones: Vec<(u16, sf_game::Cell)> = world
        .rts
        .monuments
        .iter()
        .filter(|(_, m)| m.is_bindstone())
        .map(|(id, m)| (*id, m.cell))
        .collect();
    assert!(stones.len() >= 2, "the map has two bindstones");
    let (own, held) = (stones[0], stones[1]);
    world.bind_at_start(me, own.1);
    world.bind_stone(2, held.1);
    world.bind_stone(me, held.1);
    world.bind_stone(me, own.1);
    let view = |w: &World| {
        (
            [own.0, held.0].map(|id| w.rts.monuments[&id].owner),
            w.claimed_monuments
                .iter()
                .map(|m| (m.player, m.cell))
                .collect::<Vec<_>>(),
            w.bind_points_of(me).to_vec(),
            w.active_bind_point_for(me),
        )
    };
    let want = view(&world);
    assert_eq!(want.0, [me, 2]);
    assert_eq!(want.1.len(), 3, "the held stone stands in both lists");
    assert_ne!(want.3, want.2.last().copied());
    let bytes = fresh_bytes(&env, &world, &doc, &path, "Hero");
    let (loaded, session) = reload(&env, &bytes, &doc);
    assert_eq!(view(&loaded), want, "fresh writer");
    let again = session.save_with_state(&loaded, None, &[]).unwrap();
    let (twice, _) = reload(&env, &again, &doc);
    assert_eq!(view(&twice), want, "session writer");
}

/// SAVE-01-T28: the claimed monuments are kept in the slot table's (object-id) order, not in the
/// order the player claimed them, so a save comes back with the same `players` part of the world
/// hash (the list's order is hashed there).
#[test]
fn the_claimed_monuments_keep_the_slot_order_and_come_back_equal() {
    let Some(env) = env() else { return };
    let Some((mut world, doc, path)) = played(&env, "map/campaign/000_Greyfell.map", 63) else {
        return;
    };
    // An avatar for the claim: the app installs one, a map-built world has none.
    let avatar = world.free_slot().expect("a free slot");
    world.insert(
        avatar,
        sf_game::Figure {
            owner: sf_game::avatar::HERO_OWNER,
            job: sf_game::job::JobRecord {
                task: sf_game::figure::KIND_AVATAR,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    // The app's start writes the player's statistics record (SAVE-01-T28, the engine's placement
    // 0x006BA730): without it the live world would have no record while the loaded one has the
    // file's start record.
    world.start_player_stats(sf_game::avatar::HERO_OWNER);
    // Two slots, the higher id claimed first: the live list must still read in slot order.
    let mut objects: Vec<u16> = world.rts.monuments.keys().copied().collect();
    objects.sort_unstable();
    assert!(objects.len() >= 2, "the map has two monument slots");
    let (low, high) = (objects[0], objects[objects.len() - 1]);
    let mut claimed_cells = Vec::new();
    for object in [high, low] {
        let cell = world.rts.monuments.get(&object).expect("the slot").cell;
        claimed_cells.push(cell);
        world.figure_mut(avatar).expect("the avatar").cell = cell;
        world
            .claim_monument(sf_game::avatar::HERO_OWNER, object)
            .expect("the claim");
    }
    let order: Vec<sf_game::Cell> = world.claimed_monuments.iter().map(|m| m.cell).collect();
    assert_eq!(
        order,
        vec![claimed_cells[1], claimed_cells[0]],
        "the list reads in slot order (low id first), not in claim order"
    );
    // A save and a load: the same list, and the same `players` part of the world hash.
    let bytes = fresh_bytes(&env, &world, &doc, &path, "Hero");
    let (loaded, _) = reload(&env, &bytes, &doc);
    assert_eq!(
        loaded
            .claimed_monuments
            .iter()
            .map(|m| m.cell)
            .collect::<Vec<_>>(),
        order,
        "the loaded list is the slot table's order"
    );
    assert_eq!(
        loaded.sync_report().part(sf_game::sync::Subsystem::Players),
        world.sync_report().part(sf_game::sync::Subsystem::Players),
        "the players part after a save and a load"
    );
}

/// SIM-24 (0x006F7BB2, SAVE-01-13 chunk `0x18` v3): a key a script set on a figure's x-data
/// packet - one our model does not know - is not the writer's to drop. `patch_xdata` writes the
/// keys the world derives over the source's and adds the chain progress; every other key and the
/// packet's unused slots keep the source's bytes, so a load-and-save carries the script's key
/// through unchanged.
#[test]
fn the_save_keeps_a_figure_xdata_key_it_does_not_know() {
    use std::collections::BTreeMap;

    // One packet: `u16 max_used = 1`, then `{u16 id, 32 bytes}`. The packet holds the script's key
    // 0x2A with its value in the first slot and nothing else.
    let mut payload = Vec::new();
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(&1u16.to_le_bytes());
    let mut packet = [0u8; 32];
    packet[4] = 0x2A;
    packet[10..12].copy_from_slice(&0x1234u16.to_le_bytes());
    packet[22] = 0x17;
    packet[24..26].copy_from_slice(&77u16.to_le_bytes());
    payload.extend_from_slice(&packet);

    let world = World::new(sf_game::MapGrid::flat(16), JobTable::from_millis(&[]));
    let out = sf_gamesave::rtssave::patch_xdata(
        &payload,
        &world,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
    );

    assert_eq!(
        out, payload,
        "an unknown key and an unused key slot stay as they were"
    );
    assert_eq!(out.get(8), Some(&0x2A), "the script's key");
    assert_eq!(
        out.get(14..16),
        Some(&0x1234u16.to_le_bytes()[..]),
        "and its value"
    );
}
