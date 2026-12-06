// SPDX-License-Identifier: GPL-3.0-or-later
//! The computer player survives a save (`SF2-SAVE-AI`, `SF2-AI-CLAN`): on the Gold PvP map
//! `p321` with a seat that is on, a save at tick 6000 loaded into a fresh world and a fresh seat
//! set goes on exactly as the unbroken run does to tick 15000 - the world hash and the seat's own
//! state hash (its brain, plans, timers and random stream included) agree at every tick.
//!
//! Without `SPELLFORCE2_INSTALL` the test reports that it skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::rc::Rc;

use sf2_ai::brain::{GameMode, TechBook};
use sf2_ai::Ai;
use sf2_data::ai::AiData;
use sf2_data::layers::LayerStack;
use sf2_game::{EntityClass, Product, Rng, UnitRef, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;
use sf2_save::{load_with_ai, save_with_ai};
use sf2_script::{GameWorld, ScriptMain};

/// The tick the save is taken at, and the tick the two runs are compared to.
const SAVE_TICK: u64 = 6_000;
const END_TICK: u64 = 15_000;

const SPEAR: u32 = 70;
const WORKER: u32 = 69;

struct Gold {
    stack: Rc<LayerStack>,
    image: Vec<u8>,
    data: AiData,
}

fn gold() -> Option<Gold> {
    let root = PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
    if !root.is_dir() {
        return None;
    }
    let mount = Installs::with_roots(Some(root), None, None)
        .open_campaign(Campaign::ShadowWars)
        .ok()?;
    let key = mount
        .mount()
        .keys()
        .into_iter()
        .find(|key| {
            let k = key.to_ascii_lowercase().replace('\\', "/");
            k.ends_with(".map") && k.contains("/p321_")
        })?
        .to_owned();
    let image = mount.read(&key).ok()?;
    let stack = LayerStack::from_mount(&mount).ok()?;
    let data = AiData::from_mount(&mount).ok()?;
    Some(Gold {
        stack: Rc::new(stack),
        image,
        data,
    })
}

/// The sf2ai2 1v1 setup on `p321`: both kit players take their kits, the first gets six spearmen
/// and a worker beside its hall. **Test setup, not a rule.**
fn set_up(gold: &Gold) -> (GameWorld, String) {
    let map = sf2_map::Map::parse(&gold.image).expect("the map parses");
    let mut world = World::load(&map, &gold.stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    let kits: Vec<(String, String)> = world
        .teams()
        .iter()
        .flat_map(|team| team.links.iter())
        .filter(|link| !link.kit.is_empty())
        .map(|link| (link.player.clone(), link.kit.clone()))
        .collect();
    assert!(kits.len() >= 2, "{kits:?}");
    for (player, kit) in &kits[..2] {
        world.transfer_kit(Some(&gold.stack), player, kit);
    }
    let me = kits[0].0.clone();
    let home = world
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Building && e.owner.as_deref() == Some(&me))
        .map(|e| [e.position[0], e.position[2]])
        .expect("a hall");
    for n in 0..7 {
        let unit = if n == 6 { WORKER } else { SPEAR };
        world
            .spawn_figure(
                &gold.stack,
                sf2_game::Spawn {
                    unit: UnitRef {
                        id: unit,
                        category: 2,
                    },
                    level: 1,
                    tag: None,
                    owner: Some(&me),
                    at: [home[0] + 10.0, home[1] - 12.0 + n as f32 * 3.0],
                },
            )
            .expect("a figure");
    }
    (GameWorld::with_stack(world, Rc::clone(&gold.stack)), me)
}

fn ai_for(gold: &Gold) -> Ai {
    Ai::new(
        TechBook::new(&gold.stack, &gold.data),
        GameMode::Skirmish,
        7,
    )
}

/// One world tick with the seat's decisions pushed in first - the caller's loop shape.
fn drive(game: &mut GameWorld, ai: &mut Ai) {
    for command in ai.seats.before_tick(game.world_mut(), &mut ai.brain) {
        game.world_mut().push_command(command);
    }
    game.world_mut().step();
}

#[test]
fn p321_a_saved_seat_decides_as_the_unbroken_run_does() {
    let Some(gold) = gold() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let (mut game, me) = set_up(&gold);
    let mut ai = ai_for(&gold);
    assert_eq!(ai.seats.add(me.clone()), Some(0));
    let now = game.world().tick();
    assert!(ai.seats.activate(game.world_mut(), &me, now).is_some());
    let main = ScriptMain::new(7);

    while game.world().tick() < SAVE_TICK {
        drive(&mut game, &mut ai);
    }
    assert!(ai.seats.seat(&me).expect("the seat").stats.steps > 100);
    let at_save = (game.world().state_hash(), ai.state_hash());
    let bytes = save_with_ai(&game, &main, &gold.image, Some(&ai));

    // The load: a fresh world rebuilt from the map, a fresh seat set over the same book.
    let mut loaded_main = ScriptMain::new(7);
    let mut loaded_ai = ai_for(&gold);
    let mut loaded = load_with_ai(
        &bytes,
        &gold.image,
        Rc::clone(&gold.stack),
        &mut loaded_main,
        &mut loaded_ai,
    )
    .expect("the save loads");
    assert_eq!(
        (loaded.world().state_hash(), loaded_ai.state_hash()),
        at_save,
        "the load is the saved state, AI section included"
    );

    while game.world().tick() < END_TICK {
        drive(&mut game, &mut ai);
        drive(&mut loaded, &mut loaded_ai);
        assert_eq!(
            game.world().state_hash(),
            loaded.world().state_hash(),
            "the world at tick {}",
            game.world().tick()
        );
        assert_eq!(
            ai.state_hash(),
            loaded_ai.state_hash(),
            "the seat at tick {}",
            game.world().tick()
        );
    }
    // The seat was not idle: it formed groups and sent waves in both runs.
    assert!(
        ai.brain
            .state(&me)
            .is_some_and(|state| state.stats.trained_orders + state.stats.placed_orders > 0),
        "the seat decided something"
    );
}
