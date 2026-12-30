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

#[path = "animal_respawn.rs"]
mod animal_respawn;
#[path = "api_inventory.rs"]
mod api_inventory;
#[path = "attacktarget_friendly.rs"]
mod attacktarget_friendly;
#[path = "avatar_t001.rs"]
mod avatar_t001;
#[path = "bow_grim_escort.rs"]
mod bow_grim_escort;
#[path = "campaign_chain.rs"]
mod campaign_chain;
#[path = "campaign_liannon.rs"]
mod campaign_liannon;
#[path = "campaign_maps.rs"]
mod campaign_maps;
#[path = "cutscene_campaign.rs"]
mod cutscene_campaign;
#[path = "cutscene_save.rs"]
mod cutscene_save;
#[path = "cutscene_speakers.rs"]
mod cutscene_speakers;
#[path = "cutscene_states.rs"]
mod cutscene_states;
#[path = "cutscene_t001.rs"]
mod cutscene_t001;
#[path = "dark_rohen_freeze.rs"]
mod dark_rohen_freeze;
#[path = "dialog_busy_npc.rs"]
mod dialog_busy_npc;
#[path = "dialog_type.rs"]
mod dialog_type;
#[path = "draft_verdicts.rs"]
mod draft_verdicts;
#[path = "eloni_first_visit_fires.rs"]
mod eloni_first_visit_fires;
#[path = "eloni_flood_final.rs"]
mod eloni_flood_final;
#[path = "eloni_owner_waves.rs"]
mod eloni_owner_waves;
#[path = "eloni_wave_log.rs"]
mod eloni_wave_log;
#[path = "event_script.rs"]
mod event_script;
#[path = "face_head_hook.rs"]
mod face_head_hook;
#[path = "figure_class_methods.rs"]
mod figure_class_methods;
#[path = "freegame_persist_r71.rs"]
mod freegame_persist_r71;
#[path = "gap_log.rs"]
mod gap_log;
#[path = "gate_events.rs"]
mod gate_events;
#[path = "gds_a_replay.rs"]
mod gds_a_replay;
#[path = "ghost_respawn.rs"]
mod ghost_respawn;
#[path = "greyfell_camp.rs"]
mod greyfell_camp;
#[path = "greyfell_patrol.rs"]
mod greyfell_patrol;
#[path = "greyfell_play.rs"]
mod greyfell_play;
#[path = "greyfell_t001.rs"]
mod greyfell_t001;
#[path = "greyfell_town_dialogs.rs"]
mod greyfell_town_dialogs;
#[path = "hold_position_p107.rs"]
mod hold_position_p107;
#[path = "items_give_take.rs"]
mod items_give_take;
#[path = "kill_xp_goblins.rs"]
mod kill_xp_goblins;
#[path = "kill_xp_table.rs"]
mod kill_xp_table;
#[path = "knights_handover.rs"]
mod knights_handover;
#[path = "late_script_npcs.rs"]
mod late_script_npcs;
#[path = "liannon_escort.rs"]
mod liannon_escort;
#[path = "liannon_fish.rs"]
mod liannon_fish;
#[path = "liannon_gates.rs"]
mod liannon_gates;
#[path = "liannon_owner_save.rs"]
mod liannon_owner_save;
#[path = "lost_rewards.rs"]
mod lost_rewards;
#[path = "lua_faults.rs"]
mod lua_faults;
#[path = "map_effects_scripts.rs"]
mod map_effects_scripts;
#[path = "messenger_loot.rs"]
mod messenger_loot;
#[path = "mod_events.rs"]
mod mod_events;
#[path = "mod_require.rs"]
mod mod_require;
#[path = "mp_sync.rs"]
mod mp_sync;
#[path = "npc_table_r68.rs"]
mod npc_table_r68;
#[path = "object_dialogs_final.rs"]
mod object_dialogs_final;
#[path = "object_refusal_ledger.rs"]
mod object_refusal_ledger;
#[path = "object_sweep.rs"]
mod object_sweep;
#[path = "object_table_reload.rs"]
mod object_table_reload;
#[path = "orc_wave_r47.rs"]
mod orc_wave_r47;
#[path = "p101_companions.rs"]
mod p101_companions;
#[path = "p102_skerg_handover.rs"]
mod p102_skerg_handover;
#[path = "persist.rs"]
mod persist;
#[path = "persist_lua.rs"]
mod persist_lua;
#[path = "persist_roundtrip_all.rs"]
mod persist_roundtrip_all;
#[path = "persist_t001.rs"]
mod persist_t001;
#[path = "platform_flag.rs"]
mod platform_flag;
#[path = "platform_revisit_timing.rs"]
mod platform_revisit_timing;
#[path = "quest_book.rs"]
mod quest_book;
#[path = "quest_gates_final.rs"]
mod quest_gates_final;
#[path = "quest_maps.rs"]
mod quest_maps;
#[path = "quest_solve_survey.rs"]
mod quest_solve_survey;
#[path = "randolf_walk.rs"]
mod randolf_walk;
#[path = "restore_addons.rs"]
mod restore_addons;
#[path = "revisit_proofs.rs"]
mod revisit_proofs;
#[path = "rts_spawn_counts.rs"]
mod rts_spawn_counts;
#[path = "rts_unit_exists_p207.rs"]
mod rts_unit_exists_p207;
#[path = "run_state_tail.rs"]
mod run_state_tail;
#[path = "script_clock.rs"]
mod script_clock;
#[path = "script_kills.rs"]
mod script_kills;
#[path = "script_objects.rs"]
mod script_objects;
#[path = "script_xp_award.rs"]
mod script_xp_award;
#[path = "sfsf_aoe.rs"]
mod sfsf_aoe;
#[path = "sfsf_aoe_freeaim.rs"]
mod sfsf_aoe_freeaim;
#[path = "sfsf_arrow_reflection.rs"]
mod sfsf_arrow_reflection;
#[path = "sfsf_controlled_summons.rs"]
mod sfsf_controlled_summons;
#[path = "sfsf_dwarf_tower.rs"]
mod sfsf_dwarf_tower;
#[path = "sfsf_heavy_strikes.rs"]
mod sfsf_heavy_strikes;
#[path = "sfsf_hooks12.rs"]
mod sfsf_hooks12;
#[path = "sfsf_iceblade.rs"]
mod sfsf_iceblade;
#[path = "sfsf_interference.rs"]
mod sfsf_interference;
#[path = "sfsf_job_borrow.rs"]
mod sfsf_job_borrow;
#[path = "sfsf_multiple_auras.rs"]
mod sfsf_multiple_auras;
#[path = "sfsf_orc_buildings.rs"]
mod sfsf_orc_buildings;
#[path = "sfsf_persistent_damage.rs"]
mod sfsf_persistent_damage;
#[path = "sfsf_rock_bullet_reim.rs"]
mod sfsf_rock_bullet_reim;
#[path = "sfsf_shield_wall.rs"]
mod sfsf_shield_wall;
#[path = "sfsf_template.rs"]
mod sfsf_template;
#[path = "skill_level.rs"]
mod skill_level;
#[path = "sotp_gate.rs"]
mod sotp_gate;
#[path = "spawn_effect.rs"]
mod spawn_effect;
#[path = "spawn_not_persistent.rs"]
mod spawn_not_persistent;
#[path = "spawn_rates_final.rs"]
mod spawn_rates_final;
#[path = "spawn_t001.rs"]
mod spawn_t001;
#[path = "strategy_greyfell.rs"]
mod strategy_greyfell;
#[path = "strategy_t001.rs"]
mod strategy_t001;
#[path = "teleport_event_p101.rs"]
mod teleport_event_p101;
#[path = "tutorial_goblin_wave.rs"]
mod tutorial_goblin_wave;
#[path = "urias_p206.rs"]
mod urias_p206;
