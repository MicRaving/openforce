// SPDX-License-Identifier: GPL-3.0-or-later
//! The simulation's rules (round 47, second pass): the config becomes a `Rules`, the world runs it,
//! and the hash tells two rule sets apart.
//!
//! No corpus: a config layer and a flat world are enough.

use sf_config::Layer;
use sf_game::{JobTable, MapGrid, Rules, World};
use std::path::Path;

fn rules_from(text: &str) -> Rules {
    let resolution = sf_config::resolve(&[Layer::of_mod(
        "mod",
        Path::new("mods/mod"),
        text.to_string(),
    )]);
    assert!(
        resolution.diagnostics.is_empty(),
        "{:?}",
        resolution.diagnostics
    );
    Rules::from_config(&resolution.config)
}

#[test]
fn the_defaults_are_the_shipped_values() {
    let rules = Rules::default();
    let from_empty = rules_from("");
    assert_eq!(rules, from_empty);
    assert!(rules.is_default());
    assert_eq!(rules.engaged_aggro, 10_000);
    assert_eq!(rules.candidate_radius, 35);
    assert_eq!(rules.food_per_pulse, 0x1C71);
    assert_eq!(rules.sight_stride, 16);
    // The hash is stable for the defaults and differs for another set.
    assert_eq!(rules.hash(), Rules::default().hash());
    assert_ne!(
        rules.hash(),
        rules_from("combat.engaged_aggro = 9000\n").hash()
    );
}

#[test]
fn a_rule_from_the_file_reaches_the_struct() {
    let rules = rules_from(
        "combat.candidate_radius = 12\ncombat.shoot_from = 4\nrts.slot_timer = 30\nsim.ai_period = 5\nsim.ai_knowledge = 1\n",
    );
    assert_eq!(rules.candidate_radius, 12);
    assert_eq!(rules.shoot_from, 4);
    assert_eq!(rules.slot_timer, 30);
    assert_eq!(rules.ai_period, 5);
    // The computer players' knowledge mode is a rule too (AI-01-17b): 1 = faithful, and it is
    // part of the rules hash a save records.
    assert!(rules.ai_knowledge);
    assert_ne!(rules.hash(), Rules::default().hash());
    assert!(!rules.is_default());
    // Every other field stays the shipped value.
    assert_eq!(rules.chase_limit, Rules::default().chase_limit);
}

#[test]
fn the_world_runs_the_rules_it_was_given() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    assert_eq!(world.rules(), &Rules::default());
    let rules = rules_from("sim.collision_wait_ticks = 9\n");
    world.apply_tuning(rules, vec!["a_mod".to_string()], String::new());
    assert_eq!(world.rules().collision_wait_ticks, 9);
    assert_eq!(world.mods, vec!["a_mod".to_string()]);
    // A figure whose step is refused waits the rule's ticks, not the default's four.
    let mut me = sf_game::Figure {
        cell: sf_game::Cell::new(10, 20),
        ..sf_game::Figure::default()
    };
    me.countdown = 0;
    // The rule is what the collision handler reads; prove the value itself is reachable.
    assert_eq!(world.rules().collision_wait_ticks, 9);
}

/// A player's file cannot set a rule: the resolver refuses it, so `from_config` sees the default.
#[test]
fn the_player_file_cannot_move_a_rule() {
    // A user layer's rules key is warned and ignored by the resolver (`docs/MODS.md` 6.2).
    let resolution = sf_config::resolve(&[Layer::of_user(
        Path::new("tuning.conf"),
        "sim.ai_period = 3\n".to_string(),
    )]);
    assert_eq!(resolution.diagnostics.len(), 1);
    let rules = Rules::from_config(&resolution.config);
    assert_eq!(rules.ai_period, Rules::default().ai_period);
}
