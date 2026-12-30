// SPDX-License-Identifier: GPL-3.0-or-later
// A test file keeps its own `mod common;` (nothing inside a test file changed), so one helper file
// is compiled once per including module - the work the per-file binaries did before, and clippy's
// `duplicate_mod` names exactly that deliberate shape.
#![allow(clippy::duplicate_mod)]
//! This package's integration tests, as one test binary (round 23, `docs/TESTING.md`).
//!
//! Cargo links one binary per top-level `tests/*.rs` file, and every one of them links the
//! package's whole dependency graph. Each file below is a module of this one target, so its
//! tests are named `<file stem>::<name>` and nothing inside the file changes. `autotests =
//! false` and the `[[test]]` targets are in `Cargo.toml`.
//!
//! Regenerate with `python tools/consolidate_tests.py`; `cargo xtask ci` fails when a
//! `tests/*.rs` file is neither declared here nor its own `[[test]]` target.

#[path = "aggro_greyfell.rs"]
mod aggro_greyfell;
#[path = "attack_census_r26.rs"]
mod attack_census_r26;
#[path = "attack_far_g1.rs"]
mod attack_far_g1;
#[path = "avatar_t001.rs"]
mod avatar_t001;
#[path = "build_crew.rs"]
mod build_crew;
#[path = "build_entries.rs"]
mod build_entries;
#[path = "campaign.rs"]
mod campaign;
#[path = "carrier_interrupt.rs"]
mod carrier_interrupt;
#[path = "collision_t001.rs"]
mod collision_t001;
#[path = "combat_t001.rs"]
mod combat_t001;
#[path = "devmenu_spawn_ai.rs"]
mod devmenu_spawn_ai;
#[path = "fist_attack_r26.rs"]
mod fist_attack_r26;
#[path = "follow_far_r70.rs"]
mod follow_far_r70;
#[path = "follow_t001.rs"]
mod follow_t001;
#[path = "formation_t001.rs"]
mod formation_t001;
#[path = "formation_units.rs"]
mod formation_units;
#[path = "goto_range.rs"]
mod goto_range;
#[path = "grid_t001.rs"]
mod grid_t001;
#[path = "hero_spells_r68.rs"]
mod hero_spells_r68;
#[path = "heroes.rs"]
mod heroes;
#[path = "item_use_data.rs"]
mod item_use_data;
#[path = "levelup_spells.rs"]
mod levelup_spells;
#[path = "loot_corpses_r62.rs"]
mod loot_corpses_r62;
#[path = "loot_scroll_drops.rs"]
mod loot_scroll_drops;
#[path = "loot_t001.rs"]
mod loot_t001;
#[path = "map_objects.rs"]
mod map_objects;
#[path = "march46_move_orders.rs"]
mod march46_move_orders;
#[path = "melee_contact_m44.rs"]
mod melee_contact_m44;
#[path = "midnight_r25.rs"]
mod midnight_r25;
#[path = "mirror_battle.rs"]
mod mirror_battle;
#[path = "mod_race_maps.rs"]
mod mod_race_maps;
#[path = "monster_t001.rs"]
mod monster_t001;
#[path = "monument_data.rs"]
mod monument_data;
#[path = "npc_spells_greyfell.rs"]
mod npc_spells_greyfell;
#[path = "object_talk.rs"]
mod object_talk;
#[path = "object_talk_reach.rs"]
mod object_talk_reach;
#[path = "party_r47_handover.rs"]
mod party_r47_handover;
#[path = "party_r47_items.rs"]
mod party_r47_items;
#[path = "path_t001.rs"]
mod path_t001;
#[path = "pet_chase_simfix21.rs"]
mod pet_chase_simfix21;
#[path = "plan_budget.rs"]
mod plan_budget;
#[path = "plans_order_all_races.rs"]
mod plans_order_all_races;
#[path = "quad_incremental.rs"]
mod quad_incremental;
#[path = "quad_t001.rs"]
mod quad_t001;
#[path = "race_values.rs"]
mod race_values;
#[path = "ranged_greyfell.rs"]
mod ranged_greyfell;
#[path = "ranged_t001.rs"]
mod ranged_t001;
#[path = "resources_t001.rs"]
mod resources_t001;
#[path = "retreat_t001.rs"]
mod retreat_t001;
#[path = "rts_building_level.rs"]
mod rts_building_level;
#[path = "rts_economy.rs"]
mod rts_economy;
#[path = "rts_elves_trolls.rs"]
mod rts_elves_trolls;
#[path = "rts_enter_door.rs"]
mod rts_enter_door;
#[path = "rts_far_walk_buildings.rs"]
mod rts_far_walk_buildings;
#[path = "rts_food_store.rs"]
mod rts_food_store;
#[path = "rts_greyfell.rs"]
mod rts_greyfell;
#[path = "rts_hunters.rs"]
mod rts_hunters;
#[path = "rts_monument_attack.rs"]
mod rts_monument_attack;
#[path = "rts_monument_recapture.rs"]
mod rts_monument_recapture;
#[path = "rts_place_over_figure.rs"]
mod rts_place_over_figure;
#[path = "rts_race_extension.rs"]
mod rts_race_extension;
#[path = "rts_race_new.rs"]
mod rts_race_new;
#[path = "rts_reorder_release.rs"]
mod rts_reorder_release;
#[path = "rts_t001.rs"]
mod rts_t001;
#[path = "rts_t001_economy.rs"]
mod rts_t001_economy;
#[path = "rts_t001_production.rs"]
mod rts_t001_production;
#[path = "rts_upgrades.rs"]
mod rts_upgrades;
#[path = "rts_worker_places.rs"]
mod rts_worker_places;
#[path = "rts_worker_runes_r66.rs"]
mod rts_worker_runes_r66;
#[path = "rules.rs"]
mod rules;
#[path = "script_rules.rs"]
mod script_rules;
#[path = "sight_t001.rs"]
mod sight_t001;
#[path = "spell_hero_cast_r62.rs"]
mod spell_hero_cast_r62;
#[path = "spell_inventory.rs"]
mod spell_inventory;
#[path = "spell_summon_r62.rs"]
mod spell_summon_r62;
#[path = "spellbook.rs"]
mod spellbook;
#[path = "spells_impact_records.rs"]
mod spells_impact_records;
#[path = "spells_q17_final.rs"]
mod spells_q17_final;
#[path = "spells_selfcast_r62.rs"]
mod spells_selfcast_r62;
#[path = "spells_stat_rescale.rs"]
mod spells_stat_rescale;
#[path = "spells_t001.rs"]
mod spells_t001;
#[path = "sync_hash.rs"]
mod sync_hash;
#[path = "teams.rs"]
mod teams;
#[path = "terrain_costs.rs"]
mod terrain_costs;
#[path = "titan_walk.rs"]
mod titan_walk;
#[path = "tower.rs"]
mod tower;
#[path = "tower_cast.rs"]
mod tower_cast;
#[path = "tower_guards_r66.rs"]
mod tower_guards_r66;
#[path = "tower_immobile_r68.rs"]
mod tower_immobile_r68;
#[path = "tower_shoot.rs"]
mod tower_shoot;
#[path = "trace_t001.rs"]
mod trace_t001;
#[path = "trade_greyfell.rs"]
mod trade_greyfell;
#[path = "unit_spells.rs"]
mod unit_spells;
#[path = "units_t001.rs"]
mod units_t001;
#[path = "unkillable.rs"]
mod unkillable;
#[path = "village_crew.rs"]
mod village_crew;
#[path = "walk_cadence.rs"]
mod walk_cadence;
#[path = "walk_recovery.rs"]
mod walk_recovery;
#[path = "worker_agro_r71.rs"]
mod worker_agro_r71;
#[path = "world_t001.rs"]
mod world_t001;
#[path = "xp_grants.rs"]
mod xp_grants;
#[path = "xp_t001.rs"]
mod xp_t001;
