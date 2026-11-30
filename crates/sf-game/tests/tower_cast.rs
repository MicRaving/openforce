// SPDX-License-Identifier: GPL-3.0-or-later
//! A tower's shot has no cast cue (r44 figanim): the engine's PreCast (0x006EC750) records the
//! type-1 cast effect only for a figure that is not a tower's shooter. Headless; skips without the
//! install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{greyfell_grid, install_root, job_table};
use sf_game::effects::kind::SPELL_CAST;
use sf_game::figure::figure_flags;
use sf_game::spells::SpellCatalog;
use sf_game::units::UnitCatalog;
use sf_game::{Archetype, AvatarChoice, Cell, GridPlanner, StarterKit, World};

const OWNER: u16 = 1;

fn cast_cues(world: &World) -> usize {
    world
        .visual_effects
        .iter()
        .filter(|(_, e)| e.kind == SPELL_CAST)
        .count()
}

#[test]
fn a_tower_shooter_makes_no_cast_record_and_a_figure_does() {
    let (Some(grid), Some(install)) = (greyfell_grid(), install_root()) else {
        println!("skip: install absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let mut world = World::new(grid, job_table(&install));
    world.handlers.spells = SpellCatalog::from_database(&db);
    let at = Cell::new(193, 285);
    let choice = AvatarChoice {
        archetype: Archetype::LightFighter,
        spec: 1,
        ..AvatarChoice::engine_start()
    };
    let mut hero = units.build_avatar(&choice, &StarterKit::default(), at);
    hero.cell = at;
    hero.destination = at;
    hero.owner = OWNER;
    hero.job.task = sf_game::figure::KIND_AVATAR;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.handlers.no_mana = true;
    // Berserk (spell 1588), cast on the caster itself.
    let spell = 1588;
    let mut planner = GridPlanner;
    let mut cast = |world: &mut World| -> usize {
        for _ in 0..6000 {
            if world.can_cast(slot, spell, slot).is_ok() {
                break;
            }
            world.step(&mut planner);
        }
        world.try_order_cast(slot, spell, slot).unwrap();
        let mut seen = 0;
        for _ in 0..40 {
            world.step(&mut planner);
            seen = seen.max(cast_cues(world));
        }
        seen
    };

    assert_eq!(
        cast(&mut world),
        1,
        "an ordinary caster's wind-up records the cast effect"
    );

    world.figure_mut(slot).unwrap().flags |= figure_flags::TOWER;
    assert_eq!(
        cast(&mut world),
        0,
        "a tower's shooter records no cast effect"
    );
}
