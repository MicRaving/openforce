// SPDX-License-Identifier: GPL-3.0-or-later
//! Save, load, and go on: on `p300_westguard` with its scripts and a fight, and on the PvP map
//! `p321` with the economy on, a loaded game equals the saved one and stays equal for 600 more
//! ticks (`SF2-SAVE-PROOF`). Damaged and foreign input is refused without a panic.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::goods::{LENYA, SILVER, STONE};
use sf2_game::spells::CastTarget;
use sf2_game::{
    Command, EconomyEvent, EntityClass, EntityId, JobEvent, Product, Rng, Spawn, UnitRef, World,
    NODE_FREE,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};
use sf2_save::{checksum, info, load, save, SaveError, FORMAT_VERSION};
use sf2_script::{GameWorld, MapBuild, ScriptHost, ScriptMain};

/// The spelling a script uses, as a lookup key (`SF2-PAK-MOUNT`).
fn normalise(path: &str) -> String {
    let mut s = path.replace('/', "\\");
    while let Some(rest) = s.strip_prefix(".\\") {
        s = rest.to_string();
    }
    s.split('\\')
        .map(|part| part.trim_end_matches([' ', '.']))
        .collect::<Vec<_>>()
        .join("\\")
        .to_ascii_lowercase()
}

struct Gold {
    mount: Rc<ProductMount>,
    stack: Rc<LayerStack>,
}

impl Gold {
    fn open() -> Option<Gold> {
        let root =
            PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
        if !root.is_dir() {
            return None;
        }
        let mount = Installs::with_roots(Some(root), None, None)
            .open_campaign(Campaign::ShadowWars)
            .expect("the Gold install mounts");
        let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
        Some(Gold {
            mount: Rc::new(mount),
            stack: Rc::new(stack),
        })
    }

    fn map(&self, prefix: &str) -> (String, Vec<u8>) {
        let key = self
            .mount
            .mount()
            .keys()
            .into_iter()
            .find(|key| {
                let k = key.to_ascii_lowercase().replace('\\', "/");
                k.ends_with(".map") && k.contains(&format!("/{prefix}"))
            })
            .expect("the map")
            .to_owned();
        let image = self.mount.read(&key).expect("the map image");
        (key, image)
    }

    fn world(&self, image: &[u8]) -> World {
        let map = sf2_map::Map::parse(image).expect("the map parses");
        World::load(&map, &self.stack, Product::Gold).expect("the world loads")
    }

    /// The machines of `p300_westguard`, built as the engine's map load does.
    fn p300_host(&self, image: &[u8]) -> ScriptHost {
        let dir = "base\\map\\campaign";
        let stem = "p300_westguard";
        let map = format!("{dir}\\{stem}.map");
        let platform = format!("{dir}\\{stem}\\script\\_{stem}.lua");
        let patch = format!("{dir}\\{stem}\\script\\_scriptsavegamepatch.lua");
        let mut host = ScriptHost::new(0x5F32_0001);
        let mount = Rc::clone(&self.mount);
        host.set_file_source(move |path| mount.read(&normalise(path)).ok());
        let has_patch = self.mount.contains(&normalise(&patch));
        let report = host.build_map(&MapBuild {
            platform: &platform,
            tag: &format!("_{stem}"),
            script_list: false,
            map: &map,
            map_bytes: Some(image),
            patch: has_patch.then_some(patch.as_str()),
        });
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        host
    }

    /// p300 with an avatar and the spells loaded, the scripts run for two seconds, then a fight:
    /// figures that are still there attack and cast.
    fn p300_battle(&self, image: &[u8], main: &mut ScriptMain) -> GameWorld {
        let mut world = self.world(image);
        world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
        world.load_spells(&self.stack);
        let made = world.start_campaign(&self.stack, 26, Some([100.0, 100.0]));
        assert!(!made.is_empty());
        let mut game = GameWorld::with_stack(world, Rc::clone(&self.stack));
        // The map's scripts take figures out in their first steps: pick the fighters after them.
        game.run(main, 20);
        let world = game.world_mut();
        let fighters: Vec<EntityId> = world
            .entities()
            .iter()
            .filter(|e| e.class == EntityClass::Figure && e.alive && e.stats.is_some())
            .map(|e| e.id)
            .filter(|id| world.primary_attack(*id).is_some())
            .take(24)
            .collect();
        assert!(fighters.len() >= 12, "{} fighters", fighters.len());
        // Pairs of figures are put beside each other, so blows land from the first ticks.
        for pair in fighters.as_chunks::<2>().0 {
            let at = world.entity(pair[0]).unwrap().position;
            let beside = [at[0] + 1.0, at[2]];
            let ground = world.height_at(beside[0], beside[1]);
            let other = world.entity_mut(pair[1]).unwrap();
            other.position = [beside[0], ground.unwrap_or(at[1]), beside[1]];
            other.ground = ground;
            world.push_command(Command::Attack {
                entity: pair[0],
                target: pair[1],
            });
        }
        // Fire ball, its over-time record and rage, from figures that are fighting.
        for (caster, spell) in [(1usize, 25u32), (3, 36), (5, 99)] {
            let (caster, target) = (fighters[caster], fighters[caster - 1]);
            assert!(world.learn_spell(caster, spell, 1.0));
            if let Some(stats) = world.entity_mut(caster).and_then(|e| e.stats.as_mut()) {
                stats.mana_aspect.base = 5000.0;
                stats.mana = 5000.0;
            }
            world.push_command(Command::Cast {
                caster,
                spell,
                target: CastTarget::Figure(target),
            });
        }
        game
    }
}
fn assert_same(a: &GameWorld, am: &ScriptMain, b: &GameWorld, bm: &ScriptMain, map: &[u8]) {
    assert_eq!(a.world().tick(), b.world().tick());
    assert_eq!(a.world().state_hash(), b.world().state_hash(), "world hash");
    assert_eq!(am.state_text(), bm.state_text(), "script state");
    assert_eq!(a.notes(), b.notes(), "adapter notes");
    // The whole encoded state, byte for byte: nothing the hashes leave out differs.
    assert!(save(a, am, map) == save(b, bm, map), "the saves differ");
}

/// Save the running game, load it into a freshly built one, compare, step both `ticks` more and
/// compare again.
fn round_trip(
    gold: &Gold,
    image: &[u8],
    game: &mut GameWorld,
    main: &mut ScriptMain,
    host: ScriptHost,
    ticks: u64,
) -> Vec<u8> {
    let bytes = save(game, main, image);
    let head = info(&bytes).expect("the head reads");
    assert_eq!(head.tick, game.world().tick());
    assert_eq!(head.product, Product::Gold);
    let mut loaded_main = host.main.borrow_mut();
    let mut loaded =
        load(&bytes, image, Rc::clone(&gold.stack), &mut loaded_main).expect("the save loads");
    assert_same(game, main, &loaded, &loaded_main, image);
    main.record_fires = true;
    loaded_main.record_fires = true;
    main.fire_log.clear();
    for tick in 0..ticks {
        game.step(main);
        loaded.step(&mut loaded_main);
        assert_eq!(
            game.world().state_hash(),
            loaded.world().state_hash(),
            "tick {tick} after the load"
        );
        assert_eq!(main.state_hash(), loaded_main.state_hash(), "tick {tick}");
    }
    assert_eq!(main.fire_log, loaded_main.fire_log);
    assert_same(game, main, &loaded, &loaded_main, image);
    bytes
}

#[test]
fn p300_with_scripts_and_combat_goes_on_equal_after_a_load() {
    let Some(gold) = Gold::open() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let (_, image) = gold.map("p300_");
    let host = gold.p300_host(&image);
    let mut main = host.main.borrow_mut();
    let mut game = gold.p300_battle(&image, &mut main);

    // Save early (casts under way, blows pending) and later (deaths, scripts further on).
    // Ticks 23, 65 and 720 of the run (the battle starts at tick 20).
    let mut ran = game.world().tick();
    for at in [23u64, 65, 720] {
        game.run(&mut main, at.saturating_sub(ran));
        // A path search longer than one tick's share and a command still queued.
        game.world_mut().push_command(Command::RequestPath {
            start: (10, 10),
            goal: (700, 700),
            min_state: NODE_FREE,
        });
        let walker = game
            .world()
            .entities()
            .iter()
            .find(|e| e.class == EntityClass::Figure && e.alive)
            .map(|e| e.id)
            .unwrap();
        game.world_mut().push_command(Command::Goto {
            entity: walker,
            target: [300.0, 300.0],
        });
        assert!(game.world().queued_commands() >= 2);
        let fresh = gold.p300_host(&image);
        round_trip(&gold, &image, &mut game, &mut main, fresh, 600);
        ran = game.world().tick();
        let events = game.world_mut().take_job_events();
        let spells = game.world_mut().take_spell_events();
        let blows = events
            .iter()
            .filter(|e| matches!(e, JobEvent::Blow { tick, .. } if *tick >= at))
            .count();
        println!(
            "saved at {at}: {blows} blows, {} spell events",
            spells.len()
        );
        if at == 23 {
            assert!(blows > 0 && !spells.is_empty(), "the test fights and casts");
        }
        assert!(!main.fired_transitions.is_empty(), "the scripts run");
    }
}

fn free_near(world: &World, centre: [f32; 2]) -> [f32; 2] {
    let grid = world.nodes();
    for ring in 3..30 {
        for k in 0..16 {
            let a = k as f32 * std::f32::consts::TAU / 16.0;
            let r = ring as f32 * 2.0;
            let at = [centre[0] + r * a.cos(), centre[1] + r * a.sin()];
            let (x, y) = ((at[0] / 0.7) as u32, (at[1] / 0.7) as u32);
            if (0..3).all(|d| (0..3).all(|e| grid.state(x + d, y + e) == Some(NODE_FREE))) {
                return at;
            }
        }
    }
    panic!("no free ground");
}

#[test]
fn p321_with_the_economy_goes_on_equal_after_a_load() {
    let Some(gold) = Gold::open() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let (_, image) = gold.map("p321_");
    let mut world = gold.world(&image);
    world.set_aggro_enabled(false);
    let started = world.enable_economy(&gold.stack);
    // A map load pays no kit (`SF2-WORLD-ECONOMY`); the players are the team links' with a kit.
    let players: Vec<String> = world
        .teams()
        .iter()
        .flat_map(|team| team.links.iter())
        .filter(|link| !link.kit.is_empty())
        .map(|link| link.player.clone())
        .collect();
    assert!(!players.is_empty() && started.deposits > 0);
    let mut workers = Vec::new();
    for player in &players {
        for (kind, amount) in [(STONE, 2000), (SILVER, 2000), (LENYA, 2000)] {
            world
                .inventory_mut()
                .transfer_good(player, i32::from(kind), amount);
        }
        // The player's hall on the PvP map (building 184).
        let hall = world
            .entities()
            .iter()
            .find(|e| {
                e.class == EntityClass::Building
                    && e.kind == 184
                    && e.owner.as_deref() == Some(player.as_str())
            })
            .map(|e| [e.position[0], e.position[2]])
            .expect("a hall");
        for n in 0..3usize {
            let at = free_near(&world, hall);
            let worker = world
                .spawn_figure(
                    &gold.stack,
                    Spawn {
                        // The Realm craftsman (`SF2-RTS-WORKER`).
                        unit: UnitRef {
                            id: 69,
                            category: 2,
                        },
                        level: 1,
                        tag: None,
                        owner: Some(player),
                        at,
                    },
                )
                .expect("a worker");
            workers.push((player.clone(), worker, hall, n));
        }
    }
    // A wood node (goods kind 2) accepts no worker (`SF2-WORLD-ECONOMY`), so the gather orders
    // take the gather-able deposits.
    let deposits: Vec<usize> = (0..world.deposits().len())
        .filter(|index| sf2_game::goods::LABELLED.contains(&world.deposits()[*index].goods))
        .collect();
    assert!(!deposits.is_empty(), "p321 has gather-able deposits");
    for (player, worker, hall, n) in &workers {
        match n {
            0 => world.push_command(Command::PlaceBuilding {
                player: player.clone(),
                building: 131,
                at: free_near(&world, [hall[0] + 20.0, hall[1] + 20.0]),
                builder: Some(*worker),
            }),
            _ => world.push_command(Command::Gather {
                worker: *worker,
                deposit: deposits[(*n - 1) % deposits.len()],
            }),
        }
    }
    let mut game = GameWorld::with_stack(world, Rc::clone(&gold.stack));
    let host = ScriptHost::new(7);
    let mut main = host.main.borrow_mut();
    game.run(&mut main, 40);
    assert!(game.world().economy_enabled());
    let fresh = ScriptHost::new(99);
    let bytes = round_trip(&gold, &image, &mut game, &mut main, fresh, 600);
    assert_eq!(info(&bytes).unwrap().tick, 40);
    // The economy kept working after the save point.
    assert!(game
        .world_mut()
        .take_economy_events()
        .iter()
        .any(|e| matches!(
            e,
            EconomyEvent::Delivered { tick, .. } if *tick >= 40
        )));
}

#[test]
fn damaged_foreign_and_future_saves_are_refused_and_change_nothing() {
    let Some(gold) = Gold::open() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let (_, image) = gold.map("p300_");
    let host = gold.p300_host(&image);
    let mut main = host.main.borrow_mut();
    let mut game = gold.p300_battle(&image, &mut main);
    game.run(&mut main, 10);
    let bytes = save(&game, &main, &image);

    let target = gold.p300_host(&image);
    let mut target_main = target.main.borrow_mut();
    let before = target_main.snapshot();
    let mut attempt = |bytes: &[u8], map: &[u8]| {
        let result = load(bytes, map, Rc::clone(&gold.stack), &mut target_main).map(|_| ());
        if result.is_err() {
            assert!(
                target_main.snapshot() == before,
                "an error changed the main"
            );
        } else {
            target_main.restore(&before).unwrap();
        }
        result
    };

    let mut future = bytes.clone();
    future[4..8].copy_from_slice(&(FORMAT_VERSION + 1).to_le_bytes());
    assert_eq!(
        attempt(&future, &image),
        Err(SaveError::UnsupportedVersion {
            found: FORMAT_VERSION + 1,
            supported: FORMAT_VERSION
        })
    );

    let mut other_map = image.clone();
    *other_map.last_mut().unwrap() ^= 1;
    assert_eq!(attempt(&bytes, &other_map), Err(SaveError::OtherMap));

    // Truncations: every length near both ends, and a spread of lengths between.
    let len = bytes.len();
    for cut in (0..64)
        .chain((64..len).step_by(len / 97))
        .chain(len - 64..len)
    {
        assert!(attempt(&bytes[..cut], &image).is_err(), "cut at {cut}");
    }
    // A changed byte is caught by the checksum.
    for at in (24..len).step_by(len / 61) {
        let mut bad = bytes.clone();
        bad[at] ^= 0x10;
        assert!(attempt(&bad, &image).is_err(), "byte {at}");
    }
    // Damage that the checksum does not catch (it is recomputed): the decoder and the checks
    // behind it must still not panic.
    let mut refused = 0;
    let mut tried = 0;
    for (i, at) in (24..len).step_by(len / 151).enumerate() {
        let mut bad = bytes.clone();
        bad[at] = [0xff, 0x00, 0x80, 0x01][i % 4] ^ bad[at].rotate_left(3);
        let sum = checksum(&bad[24..]);
        bad[16..24].copy_from_slice(&sum.to_le_bytes());
        tried += 1;
        refused += usize::from(attempt(&bad, &image).is_err());
    }
    // And a cut payload with a matching length and checksum.
    for cut in (24..len).step_by(len / 53) {
        let mut bad = bytes[..cut].to_vec();
        let length = (bad.len() - 24) as u64;
        let sum = checksum(&bad[24..]);
        bad[8..16].copy_from_slice(&length.to_le_bytes());
        bad[16..24].copy_from_slice(&sum.to_le_bytes());
        assert!(attempt(&bad, &image).is_err(), "payload cut at {cut}");
    }
    println!("save: {len} bytes; {refused} of {tried} forged byte changes refused");

    // A main with other machines (here: none) does not take the script state.
    let mut empty = ScriptMain::new(1);
    assert!(matches!(
        load(&bytes, &image, Rc::clone(&gold.stack), &mut empty).map(|_| ()),
        Err(SaveError::Script(_))
    ));
    assert_eq!(attempt(&bytes, &image), Ok(()));
}

#[test]
fn spell_books_bars_and_memory_survive_a_load() {
    let Some(gold) = Gold::open() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let (_, image) = gold.map("p301_");
    let mut world = gold.world(&image);
    world.set_aggro_enabled(false);
    world.load_spells(&gold.stack);
    assert!(!world
        .start_campaign(&gold.stack, 26, Some([100.0, 100.0]))
        .is_empty());
    let at = world.add_hero(&gold.stack, "pl_Human", 9).expect("Lya");
    world.add_avatar_xp("pl_Human", 400);
    let name = world.player_rpg("pl_Human").unwrap().heroes[&at]
        .template
        .clone();
    let lya = world
        .spawn_hero(&gold.stack, "pl_Human", &name, [104.0, 100.0])
        .expect("her figure");
    world.set_fill_bar_from_book(true);
    let stores = world
        .spell_stores("pl_Human", sf2_game::Who::Hero(at))
        .unwrap()
        .clone();
    assert!(stores.bar.contains(13), "{stores:?}");
    let mut game = GameWorld::with_stack(world, Rc::clone(&gold.stack));
    let host = ScriptHost::new(7);
    let mut main = host.main.borrow_mut();
    game.run(&mut main, 5);
    let fresh = ScriptHost::new(99);
    // The recast of the memorize is still running at the save point.
    round_trip(&gold, &image, &mut game, &mut main, fresh, 100);
    let bytes = save(&game, &main, &image);
    let target = ScriptHost::new(3);
    let mut target_main = target.main.borrow_mut();
    let loaded = load(&bytes, &image, Rc::clone(&gold.stack), &mut target_main).unwrap();
    assert!(loaded.world().fills_bar_from_book());
    assert_eq!(
        loaded
            .world()
            .spell_stores("pl_Human", sf2_game::Who::Hero(at)),
        Some(&stores)
    );
    let memory = |w: &World| {
        w.entity(lya)
            .unwrap()
            .stats
            .as_ref()
            .unwrap()
            .spells
            .clone()
    };
    assert_eq!(memory(loaded.world()), memory(game.world()));
    assert!(memory(loaded.world()).entry(13).unwrap().ready_tick > 0);
}
