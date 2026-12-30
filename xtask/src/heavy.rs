// SPDX-License-Identifier: GPL-3.0-or-later
//! The heavy tests: corpus walks, video decodes and encoder runs that take minutes. They are
//! `#[ignore = "heavy: ..."]`, so `cargo test` and `ci` never run them; this module is the one
//! place that knows which binaries hold them and when they are owed (`docs/TESTING.md`).
//!
//! * `cargo xtask heavy [--only <bin>] [--changed <base>] [--list] [--deliberate]` runs
//!   `cargo test -p <pkg> --test all -- --ignored <file stem>::` for a file that is a module of
//!   its package's one integration binary (round 23), `--test <file>` for the few that keep their
//!   own binary, and `--bin <bin>` for unit tests in an app.
//! * A binary is selected by `--changed` only when a file of its OWN package changed - never
//!   through the dependents closure that picks the ordinary tests (`relevance::test_packages`).
//! * `ci` prints [`ci_notice`], so a green `ci` never looks like it ran these.

use std::path::Path;
use std::process::Command;

/// How the binary is addressed on the cargo command line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    /// An integration test file that is a module of its package's `all` binary (round 23):
    /// `--test all -- <stem>::`. The name is the file stem (`--only` matches it).
    Test(&'static str),
    /// An integration test file that keeps a binary of its own (process-global state, game
    /// processes; `xtask::testtargets::OWN_BINARY`): `--test <name>`.
    OwnTest(&'static str),
    /// A unit-test module inside an application binary: `--bin <name>`.
    Bin(&'static str),
    /// A unit-test module inside a package's library: `--lib`; the name is what `--only`
    /// matches.
    Lib(&'static str),
}

/// One package's heavy binary and the ignored tests in it.
pub struct HeavyBin {
    pub package: &'static str,
    /// The package directory relative to the workspace root.
    pub dir: &'static str,
    pub target: Target,
    /// The source file holding the tests (for the registry self-check).
    pub file: &'static str,
    /// The heavy tests: each is `#[ignore = "heavy: ..."]` in `file`.
    pub tests: &'static [&'static str],
    /// Ignored tests of the same binary that need a deliberate request (tens of minutes, or an
    /// inventory run); they never run without `--deliberate`.
    pub deliberate: &'static [&'static str],
}

impl HeavyBin {
    /// The name `--only` matches: the file stem.
    pub fn name(&self) -> &'static str {
        match self.target {
            Target::Test(n) | Target::OwnTest(n) | Target::Bin(n) | Target::Lib(n) => n,
        }
    }

    pub fn label(&self) -> String {
        format!("{}/{}", self.package, self.file_stem())
    }

    fn file_stem(&self) -> &str {
        Path::new(self.file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
    }
}

macro_rules! bin {
    ($pkg:literal, $dir:literal, $target:expr, $file:literal, [$($t:literal),* $(,)?]) => {
        bin!($pkg, $dir, $target, $file, [$($t),*], [])
    };
    ($pkg:literal, $dir:literal, $target:expr, $file:literal, [$($t:literal),* $(,)?], [$($d:literal),* $(,)?]) => {
        HeavyBin {
            package: $pkg,
            dir: $dir,
            target: $target,
            file: $file,
            tests: &[$($t),*],
            deliberate: &[$($d),*],
        }
    };
}

/// The registry: package -> heavy binaries. Kept honest by `registry_matches_the_sources`.
pub const REGISTRY: &[HeavyBin] = &[
    bin!(
        "sf-modrepo",
        "crates/sf-modrepo",
        Target::Test("all"),
        "crates/sf-modrepo/tests/fuzz.rs",
        ["fuzz::seeded_fuzz_100k_never_panics"]
    ),
    bin!(
        "sfkit",
        "apps/sfkit",
        Target::Lib("sfkit"),
        "apps/sfkit/src/hdcombine.rs",
        ["hdcombine::tests::every_stem_of_the_old_packs_resolves_to_the_chosen_source"]
    ),
    bin!(
        "openforce",
        "apps/openforce",
        Target::Bin("openforce"),
        "apps/openforce/src/play/face.rs",
        [
            "play::face::tests::cutscene_speakers_begin_their_first_line_on_the_modelled_head",
            "play::face::tests::measure_the_scene_build_without_heads"
        ]
    ),
    bin!(
        "openforce",
        "apps/openforce",
        Target::Test("real_overhaul"),
        "apps/openforce/tests/real_overhaul.rs",
        [
            "what_the_overhauls_database_changes",
            "every_map_of_the_overhaul_loads"
        ]
    ),
    bin!(
        "openforce-setup",
        "apps/openforce-setup",
        Target::Bin("openforce-setup"),
        "apps/openforce-setup/src/job.rs",
        ["job::tests::the_faces_stage_runs_end_to_end_on_the_install_with_a_small_limit"]
    ),
    bin!(
        "openforce-setup",
        "apps/openforce-setup",
        Target::Bin("openforce-setup"),
        "apps/openforce-setup/src/modconv.rs",
        ["modconv::tests::the_real_overhaul_archive_is_imported_as_an_overhaul_package"]
    ),
    bin!(
        "openforce-setup",
        "apps/openforce-setup",
        Target::Bin("openforce-setup"),
        "apps/openforce-setup/src/packs.rs",
        ["packs::tests::the_owners_real_uploads_are_recognised_and_placed"]
    ),
    bin!(
        "openforce-setup",
        "apps/openforce-setup",
        Target::Bin("openforce-setup"),
        "apps/openforce-setup/src/tools.rs",
        ["tools::tests::real_tools_download_through_the_setup"]
    ),
    bin!(
        "sf-mod",
        "crates/sf-mod",
        Target::Test("real_overhaul_scripts"),
        "crates/sf-mod/tests/real_overhaul_scripts.rs",
        ["the_overhauls_scripts"]
    ),
    // L0's seeded handover fuzz; the registry self-check finds every `heavy:` ignore.
    bin!(
        "sf-mod",
        "crates/sf-mod",
        Target::Test("all"),
        "crates/sf-mod/tests/handover.rs",
        ["handover::seeded_mutation_of_a_handover_never_panics_long"]
    ),
    bin!(
        "sf-net",
        "crates/sf-net",
        Target::Test("nat_real"),
        "crates/sf-net/tests/nat_real.rs",
        ["the_mapping_chain_reaches_this_machines_router"]
    ),
    bin!(
        "sf-render",
        "crates/sf-render",
        Target::Test("cloth_collision"),
        "crates/sf-render/tests/cloth_collision.rs",
        ["cloth_cost_bench"]
    ),
    bin!(
        "sf-facefit",
        "crates/sf-facefit",
        Target::Test("orc"),
        "crates/sf-facefit/tests/orc.rs",
        ["the_tusks_move_rigidly_with_the_jaw_beside_them"]
    ),
    bin!(
        "sf-render",
        "crates/sf-render",
        Target::Test("effects_corpus"),
        "crates/sf-render/tests/effects_corpus.rs",
        ["survey_spell_stage_lights"]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("rts_spawn_counts"),
        "crates/sf-scriptapi/tests/rts_spawn_counts.rs",
        [
            "eloni_camps_grow_by_their_spawn_rules",
            "leafshade_camps_grow_by_their_spawn_rules",
            "the_shiel_camps_grow_by_their_spawn_rules"
        ]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("eloni_owner_waves"),
        "crates/sf-scriptapi/tests/eloni_owner_waves.rs",
        ["the_bridge_camp_waits_behind_the_gate_and_attacks_once_it_opens"]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("object_sweep"),
        "crates/sf-scriptapi/tests/object_sweep.rs",
        ["every_scripted_gate_and_object_change_opens_a_route_on_its_map"]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("object_dialogs_final"),
        "crates/sf-scriptapi/tests/object_dialogs_final.rs",
        ["every_order_of_dawn_object_dialog_opens_and_reaches_its_quest"]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("quest_gates_final"),
        "crates/sf-scriptapi/tests/quest_gates_final.rs",
        ["every_order_of_dawn_gate_opens_and_the_route_it_closed_crosses"]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("persist_roundtrip_all"),
        "crates/sf-scriptapi/tests/persist_roundtrip_all.rs",
        ["every_campaign_platform_round_trips"]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("revisit_proofs"),
        "crates/sf-scriptapi/tests/revisit_proofs.rs",
        ["eloni_camps_on_a_first_entry_and_after_leaving_and_returning"]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("spawn_rates_final"),
        "crates/sf-scriptapi/tests/spawn_rates_final.rs",
        [
            "eloni_camps_grow_at_the_rate_their_rules_state_both_ways",
            "the_global_spawn_duration_stops_every_later_wave",
            "the_bridge_camp_waits_behind_the_shut_gate_and_leaves_when_it_opens"
        ]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("eloni_flood_final"),
        "crates/sf-scriptapi/tests/eloni_flood_final.rs",
        [
            "the_gate_releases_every_standing_wave_and_the_camps_stay_capped",
            "the_first_pass_after_a_load_keeps_the_home_crew",
            "probe_the_lake_pack_aggro_range",
            "the_camps_pile_one_wave_per_attack_frequency_behind_the_shut_gate"
        ]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("eloni_first_visit_fires"),
        "crates/sf-scriptapi/tests/eloni_first_visit_fires.rs",
        ["eloni_spawn_fires_per_group_on_a_first_visit"]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("eloni_wave_log"),
        "crates/sf-scriptapi/tests/eloni_wave_log.rs",
        [
            "the_waves_of_eloni_around_the_gates_opening",
            "the_camps_in_the_gate_open_steady_state"
        ]
    ),
    bin!(
        "openforce",
        "apps/openforce",
        Target::Bin("openforce"),
        "apps/openforce/src/shell/perf_tests.rs",
        [
            "shell::perf_tests::the_hud_layer_of_a_large_selection_is_measured",
            "shell::perf_tests::the_hud_layer_while_a_selection_walks_is_measured"
        ]
    ),
    bin!(
        "openforce",
        "apps/openforce",
        Target::Bin("openforce"),
        "apps/openforce/src/shell/saving.rs",
        [
            "shell::saving::revisit_tests::every_scripted_gate_of_every_campaign_map_draws_its_state_fresh_and_after_a_load",
            "shell::saving::revisit_tests::hurt_orcs_of_every_type_on_leafshade_limp_on_their_walk_through_the_app",
            "shell::saving::revisit_tests::probe_a_fleeing_goblin_on_leafshade",
            "shell::saving::revisit_tests::every_unit_type_on_leafshade_walks_limps_and_flees_without_a_jump",
            "shell::saving::revisit_tests::the_owners_paths_to_leafshades_gate_draw_it_in_its_state",
            "shell::saving::revisit_tests::leafshade_gate_leaf_survives_a_long_session"
        ]
    ),
    bin!(
        "openforce",
        "apps/openforce",
        Target::Bin("openforce"),
        "apps/openforce/src/intro.rs",
        ["intro::tests::extro_first_picture_after_the_trigger", "intro::tests::start_times_of_the_converted_movies"]
    ),
    bin!(
        "sf-meshhd",
        "crates/sf-meshhd",
        Target::Test("figure_smoothness"),
        "crates/sf-meshhd/tests/figure_smoothness.rs",
        [
            "figure_outlines_round",
            "figure_seams_stay_closed",
            "figure_skins_stay_bound"
        ]
    ),
    bin!(
        "sf-meshhd",
        "crates/sf-meshhd",
        Target::Lib("smooth"),
        "crates/sf-meshhd/src/smooth.rs",
        ["smooth::tests::every_figure_gets_the_surface"]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::Test("quest_solve_survey"),
        "crates/sf-scriptapi/tests/quest_solve_survey.rs",
        ["every_item_quest_state_or_kill_gated_solve_reaches_solved"]
    ),
    bin!(
        "sf-game",
        "crates/sf-game",
        Target::Test("rts_worker_places"),
        "crates/sf-game/tests/rts_worker_places.rs",
        ["survey_site_fill"]
    ),
    bin!(
        "sf-game",
        "crates/sf-game",
        Target::Test("all"),
        "crates/sf-game/tests/mirror_battle.rs",
        ["mirror_battle::archers_and_mages_against_swordsmen_in_numbers"]
    ),
    bin!(
        "sf-game",
        "crates/sf-game",
        Target::Lib("sf_game"),
        "crates/sf-game/src/battle.rs",
        ["battle::tests::battle_index_bench_prints_old_vs_new_per_pass"]
    ),
    bin!(
        "sf-game",
        "crates/sf-game",
        Target::Lib("sf_game"),
        "crates/sf-game/src/map.rs",
        ["map::tests::water_guard_sweep_over_shipped_and_retail_maps"]
    ),
    bin!(
        "sf-io",
        "crates/sf-io",
        Target::Test("vfs"),
        "crates/sf-io/tests/vfs.rs",
        ["corpus_census_and_real_reads"]
    ),
    bin!(
        "sf-io",
        "crates/sf-io",
        Target::Test("bik_transcode"),
        "crates/sf-io/tests/bik_transcode.rs",
        [
            "corpus_every_cutscene_matches_the_documented_container_numbers",
            "corpus_one_cutscene_transcodes_and_both_instruments_agree",
            "corpus_one_cutscene_stream_pair_decodes_to_the_container",
            "corpus_the_crop_pass_measures_the_documented_crops_and_credits_converts"
        ]
    ),
    bin!(
        "sf-io",
        "crates/sf-io",
        Target::Test("video_stream"),
        "crates/sf-io/tests/video_stream.rs",
        [
            "the_real_stream_decodes_to_the_containers_frame_count_and_is_deterministic",
            "all_seven_decode_to_their_containers_numbers"
        ]
    ),
    bin!(
        "sf-audio",
        "crates/sf-audio",
        Target::Test("adts_decode"),
        "crates/sf-audio/tests/adts_decode.rs",
        ["the_cutscene_audio_window_equals_the_containers_duration"]
    ),
    bin!(
        "sf-audio",
        "crates/sf-audio",
        Target::Test("census"),
        "crates/sf-audio/tests/census.rs",
        ["the_loose_file_census_decodes_every_file"],
        ["the_full_pak_census_decodes_every_payload"]
    ),
    bin!(
        "sf-render",
        "crates/sf-render",
        Target::Test("all"),
        "crates/sf-render/tests/buildup_parts.rs",
        [
            "buildup_parts::the_census_of_every_kind",
            "buildup_parts::the_sheets_of_every_kind"
        ]
    ),
    bin!(
        "sf-render",
        "crates/sf-render",
        Target::Test("video_pixels"),
        "crates/sf-render/tests/video_pixels.rs",
        ["intro3_decodes_to_pixels"]
    ),
    bin!(
        "sf-image",
        "crates/sf-image",
        Target::Test("ktx2_gamedata"),
        "crates/sf-image/tests/ktx2_gamedata.rs",
        ["every_converted_ktx2_parses_with_levels"]
    ),
    bin!(
        "sf-image",
        "crates/sf-image",
        Target::Test("corpus"),
        "crates/sf-image/tests/corpus.rs",
        [
            "texture_and_cursor_decode_completely",
            "whole_corpus_textures_decode",
            "every_bc_file_slices_into_blocks_and_decodes_the_same_texels"
        ]
    ),
    bin!(
        "sf-convert",
        "crates/sf-convert",
        Target::Test("corpus"),
        "crates/sf-convert/tests/corpus.rs",
        ["the_whole_5861_msb_corpus_converts_with_zero_failures"]
    ),
    bin!(
        "sf-lua",
        "crates/sf-lua",
        Target::Test("corpus"),
        "crates/sf-lua/tests/corpus.rs",
        ["every_official_script_compiles"]
    ),
    bin!(
        "sf-assets",
        "crates/sf-assets",
        Target::Test("msb_corpus"),
        "crates/sf-assets/tests/msb_corpus.rs",
        [
            "corpus_5861_msb_files_parse_validate_and_close",
            "material_texture_names_resolve_over_the_corpus",
            "a_mip_level_names_a_square_dimension_over_the_corpus",
            "the_material_tiling_u_agrees_with_the_msh_over_the_corpus",
            "the_material_bounds_field_is_the_submesh_vertex_box_over_the_corpus",
            "the_second_texture_stage_is_the_msh_bump_map_over_the_corpus"
        ]
    ),
    // The SF2 script host's corpus acceptance: it builds every campaign map of the four campaigns
    // and the three DLC campaigns through the GDS userdata, then steps each for 60 s twice
    // (`SF2-SCRIPT-ENTITYSCRIPTS`, `docs/spec/SF2-SCRIPT.md`). Both halves read the whole install,
    // so they are opt-in (`docs/TESTING.md`, "Heavy tests").
    bin!(
        "sf2-script",
        "crates/sf2-script",
        Target::Test("corpus"),
        "crates/sf2-script/tests/corpus.rs",
        [
            "every_campaign_map_builds_its_state_machines",
            "every_campaign_map_runs_60s_deterministically"
        ]
    ),
    // The batch-six script classes' headless acceptance: ten simulated minutes on each of p303,
    // p304, p300 and p305, and the batch-seven census: ten simulated minutes on every Shadow Wars
    // campaign map (p300..p320), printing what is still unmodelled (`SF2-SCRIPT-CMD-HATE`,
    // `-FOWCOVER`, `-PLAYERTEAMTRANSFER`, `-KILLBUILDING`).
    bin!(
        "sf2-script",
        "crates/sf2-script",
        Target::Test("gameworld"),
        "crates/sf2-script/tests/gameworld.rs",
        [
            "the_batch_six_maps_ten_minutes_lose_the_batch_six_classes",
            "every_shadow_wars_map_ten_minutes_prints_the_unmodelled_tail"
        ]
    ),
    // The two computer players of a p321 skirmish played to the end, twice and across a save
    // (`SF2-SKIRMISH-ENDRULE`).
    bin!(
        "sf2-save",
        "crates/sf2-save",
        Target::Test("endrule"),
        "crates/sf2-save/tests/endrule.rs",
        ["p321_two_computer_seats_end_with_one_side_out_and_the_other_won"]
    ),
    // SF2 (the merge): the loose-tree walk of the Faith in Destiny and Demons of the Past installs,
    // which ship their content as files rather than PAKs (`docs/spec/SF2-ASSETS.md`).
    bin!(
        "sf2-assets",
        "crates/sf2-assets",
        Target::Test("loose"),
        "crates/sf2-assets/tests/loose.rs",
        ["every_loose_drawing_resource_closes"]
    ),
    // SF2 world: the derived blocking grid against the stored one on all 112 maps of the Gold
    // install, and the headless world of every map built and stepped (`SF2-WORLD-BLOCK`).
    bin!(
        "sf2-game",
        "crates/sf2-game",
        Target::Test("corpus"),
        "crates/sf2-game/tests/corpus.rs",
        ["the_derived_blocking_grid_matches_the_stored_one_on_the_measured_share"]
    ),
    // SF2 loot: the measured loot census of every Shadow Wars map (`SF2-LOOT`).
    bin!(
        "sf2-game",
        "crates/sf2-game",
        Target::Test("loot"),
        "crates/sf2-game/tests/loot.rs",
        ["the_shadow_wars_maps_carry_the_measured_loot_census"]
    ),
    // SF2 (the merge): every effect XML of the three installs, its references resolved (SF2-EFFECTS).
    bin!(
        "sf2-effects",
        "crates/sf2-effects",
        Target::Test("corpus"),
        "crates/sf2-effects/tests/corpus.rs",
        ["every_effect_parses_and_every_reference_resolves"]
    ),
    bin!(
        "sf-assets",
        "crates/sf-assets",
        Target::Test("animation_corpus"),
        "crates/sf-assets/tests/animation_corpus.rs",
        [
            "bob_census_reproduces_the_knowledge_base_exactly",
            "bor_census_reads_every_skeleton_and_its_records",
            "the_781_bsi_sidecars_pair_one_to_one_with_skinning_meshes",
            "the_model_loader_loads_every_skeleton_and_binds_or_refuses_every_paired_animation",
            "the_figure_rig_binding_covers_the_clips_with_no_same_stem_skeleton",
            "the_skeleton_identity_separates_the_bones_from_the_mesh",
            "the_meshes_bone_palette_names_the_rigs_own_bones",
            "the_archives_name_no_animation_file_the_loose_tree_lacks",
            "msh_census_reads_every_krass_mesh_and_preserves_its_sections"
        ]
    ),
    bin!(
        "sf-scriptapi",
        "crates/sf-scriptapi",
        Target::OwnTest("lua55_equivalence"),
        "crates/sf-scriptapi/tests/lua55_equivalence.rs",
        ["migrated_scripts_end_in_the_same_state"],
        ["every_campaign_map_migrates_to_the_same_state"]
    ),
    bin!(
        "sfkit",
        "apps/sfkit",
        Target::Lib("mp"),
        "apps/sfkit/src/mp.rs",
        ["mp::tests::two_and_four_seats_on_two_maps_play_3000_ticks_without_divergence"]
    ),
    bin!(
        "sfkit",
        "apps/sfkit",
        Target::Lib("assets_convert"),
        "apps/sfkit/src/assets_convert.rs",
        ["assets_convert::tests::probes_the_upscale_timing_on_200_real_textures"]
    ),
    bin!(
        "sfkit",
        "apps/sfkit",
        Target::Test("video_totals"),
        "apps/sfkit/tests/video_totals.rs",
        [
            "the_seven_cutscenes_transcode_to_the_documented_byte_total",
            "the_seven_cutscenes_decode_to_the_documented_playback_total"
        ]
    ),
    bin!(
        "sfkit",
        "apps/sfkit",
        Target::Test("video_play"),
        "apps/sfkit/tests/video_play.rs",
        ["the_real_pair_decodes_to_the_containers_numbers_and_plays_through_the_audio_path"]
    ),
    bin!(
        "sfkit",
        "apps/sfkit",
        Target::Test("video_cue"),
        "apps/sfkit/tests/video_cue.rs",
        [
            "every_trigger_resolves_to_the_file_the_cue_lane_pinned",
            "a_campaign_trigger_plays_its_own_file_and_a_wrong_slot_is_refused_by_the_frames",
            "credits_is_a_plain_name_and_plays_without_an_audio_track"
        ]
    ),
    bin!(
        "sfkit",
        "apps/sfkit",
        Target::Test("video_present"),
        "apps/sfkit/tests/video_present.rs",
        [
            "the_real_mid_stream_frame_is_drawn_and_is_not_black",
            "the_pacing_report_agrees_with_the_frame_count",
            "without_a_presentation_the_published_report_is_unchanged"
        ]
    ),
    bin!(
        "editor",
        "apps/editor",
        Target::Bin("editor"),
        "apps/editor/src/cinematic/parse.rs",
        ["cinematic::parse::tests::shipped_cutscene_scripts_parse"]
    ),
    bin!(
        "editor",
        "apps/editor",
        Target::Bin("editor"),
        "apps/editor/src/assets/usages.rs",
        ["assets::usages::tests::corpus_a_texture_is_named_by_the_meshes_materials"]
    ),
    bin!(
        "editor",
        "apps/editor",
        Target::Bin("editor"),
        "apps/editor/src/campaign/proof.rs",
        [
            "campaign::proof::tests::the_mini_campaign_is_built_packed_installed_and_walked",
            "campaign::proof::tests::a_quest_made_in_the_quest_editor_runs_and_opens_the_next_map"
        ]
    ),
];

/// The registry rows owed for the changed paths: a row is owed when a changed path lies inside
/// its OWN package directory. No dependents closure: a change in `sf-io` does not owe sfkit's
/// video tests, and a `docs/` change owes nothing.
pub fn owed<'a>(paths: &[String], registry: &'a [HeavyBin]) -> Vec<&'a HeavyBin> {
    registry
        .iter()
        .filter(|b| {
            paths.iter().any(|raw| {
                let p = raw.replace('\\', "/");
                p.starts_with(&format!("{}/", b.dir))
            })
        })
        .collect()
}

/// Rows whose binary name or label matches `only` (comma separated; `pkg`, `bin` or `pkg/bin`).
pub fn filter_only<'a>(rows: Vec<&'a HeavyBin>, only: Option<&str>) -> Vec<&'a HeavyBin> {
    let Some(only) = only else { return rows };
    let wanted: Vec<&str> = only
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    rows.into_iter()
        .filter(|b| {
            wanted
                .iter()
                .any(|w| *w == b.name() || *w == b.package || *w == b.label())
        })
        .collect()
}

/// The cargo arguments that run one row's heavy tests. Deliberate tests are named in when asked
/// for and skipped otherwise.
pub fn cargo_args(b: &HeavyBin, deliberate: bool) -> Vec<String> {
    let mut args: Vec<String> = vec!["test".into(), "-p".into(), b.package.into()];
    match b.target {
        // A module of the package's one integration binary: its file stem is the module name, so
        // the prefix filter runs exactly the tests of that file and no other file's.
        Target::Test(_) => args.extend(["--test".into(), "all".into()]),
        Target::OwnTest(n) => args.extend(["--test".into(), n.into()]),
        Target::Bin(n) => args.extend(["--bin".into(), n.into()]),
        Target::Lib(_) => args.push("--lib".into()),
    }
    args.extend(["--".into(), "--ignored".into()]);
    match b.target {
        // A file's own tests, plus (unless asked for) a skip for the deliberate ones.
        Target::Test(stem) => {
            args.push(format!("{stem}::"));
            if !deliberate {
                for d in b.deliberate {
                    args.extend(["--skip".into(), (*d).to_string()]);
                }
            }
        }
        Target::OwnTest(_) => {
            if !deliberate {
                for d in b.deliberate {
                    args.extend(["--skip".into(), (*d).to_string()]);
                }
            }
        }
        // A unit-test module shares its binary with other ignored tests: name ours.
        Target::Bin(_) | Target::Lib(_) => {
            args.push("--exact".into());
            args.extend(b.tests.iter().map(|t| (*t).to_string()));
        }
    }
    args
}

/// The line `ci` prints: the ignored heavy tests it did not run, per binary.
pub fn ci_notice() -> Vec<String> {
    let total: usize = REGISTRY.iter().map(|b| b.tests.len()).sum();
    let mut out = vec![format!(
        "[heavy] NOT RUN by ci: {total} ignored tests in {} binaries (cargo xtask heavy --list)",
        REGISTRY.len()
    )];
    for b in REGISTRY {
        out.push(format!(
            "[heavy]   {}: {} ignored",
            b.label(),
            b.tests.len()
        ));
    }
    out
}

pub struct Options<'a> {
    pub only: Option<&'a str>,
    pub changed: Option<&'a str>,
    pub list: bool,
    pub deliberate: bool,
}

/// The selection for `opts`; `Err` when the changed paths cannot be read.
pub fn select<'a>(
    root: &Path,
    opts: &Options<'_>,
    registry: &'a [HeavyBin],
) -> Result<Vec<&'a HeavyBin>, String> {
    let rows: Vec<&HeavyBin> = match opts.changed {
        Some(base) => owed(&crate::relevance::changed_paths(root, base)?, registry),
        None => registry.iter().collect(),
    };
    Ok(filter_only(rows, opts.only))
}

pub fn run(root: &Path, opts: Options<'_>) -> i32 {
    let rows = match select(root, &opts, REGISTRY) {
        Ok(r) => r,
        Err(e) => {
            println!("[heavy] FAIL {e}");
            return 1;
        }
    };
    match opts.changed {
        Some(base) => println!("[heavy] --changed {base}: {} binary(ies) owed", rows.len()),
        None => println!("[heavy] {} binary(ies) selected", rows.len()),
    }
    if rows.is_empty() {
        println!("[heavy] nothing owed");
        return 0;
    }
    let mut failed = false;
    for b in rows {
        let args = cargo_args(b, opts.deliberate);
        println!("[heavy] {}: cargo {}", b.label(), args.join(" "));
        if opts.list {
            for t in b.tests {
                println!("[heavy]     {t}");
            }
            continue;
        }
        let ok = Command::new("cargo")
            .args(&args)
            .current_dir(root)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        println!("[heavy] {} {}", b.label(), if ok { "OK" } else { "FAIL" });
        failed |= !ok;
    }
    i32::from(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    fn labels(rows: &[&HeavyBin]) -> Vec<String> {
        rows.iter().map(|b| b.label()).collect()
    }

    #[test]
    fn a_docs_only_change_owes_nothing() {
        assert!(owed(
            &p(&["docs/TESTING.md", "AGENTS.md", ".claude/x.md"]),
            REGISTRY
        )
        .is_empty());
    }

    #[test]
    fn an_sfkit_change_owes_only_sfkit_never_its_dependencies() {
        let rows = owed(&p(&["apps/sfkit/src/main.rs"]), REGISTRY);
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|b| b.package == "sfkit"));
    }

    #[test]
    fn an_sf_render_change_owes_the_render_binary_not_the_dependents() {
        let rows = owed(&p(&["crates/sf-render\\src\\video.rs"]), REGISTRY);
        // sf-render's own heavy binaries (cloth collision, the effects and buildup censuses and
        // the video pixels), no dependent's.
        assert_eq!(
            labels(&rows),
            vec![
                "sf-render/cloth_collision".to_string(),
                "sf-render/effects_corpus".to_string(),
                "sf-render/buildup_parts".to_string(),
                "sf-render/video_pixels".to_string()
            ]
        );
    }

    #[test]
    fn a_change_in_a_dependency_does_not_owe_the_dependents_heavy_tests() {
        // sf-io is below sfkit and sf-render: its change owes sf-io's binaries only.
        let rows = owed(&p(&["crates/sf-io/src/vfs.rs"]), REGISTRY);
        assert!(rows.iter().all(|b| b.package == "sf-io"));
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn a_neighbouring_directory_with_the_same_prefix_is_not_the_package() {
        assert!(owed(&p(&["crates/sf-io-extra/src/lib.rs"]), REGISTRY).is_empty());
    }

    #[test]
    fn only_filters_by_binary_package_or_label() {
        let all: Vec<&HeavyBin> = REGISTRY.iter().collect();
        assert_eq!(filter_only(all.clone(), Some("video_totals")).len(), 1);
        assert_eq!(filter_only(all.clone(), Some("sf-lua")).len(), 1);
        assert_eq!(filter_only(all.clone(), Some("sf-image/corpus")).len(), 1);
        assert_eq!(filter_only(all, Some("nope")).len(), 0);
    }

    #[test]
    fn the_deliberate_tests_are_skipped_unless_asked_for() {
        let b = REGISTRY.iter().find(|b| b.name() == "census").unwrap();
        let quiet = cargo_args(b, false).join(" ");
        assert!(quiet.contains("--skip the_full_pak_census_decodes_every_payload"));
        let asked = cargo_args(b, true).join(" ");
        assert!(!asked.contains("--skip"));
        // A file that is a module of its package's one integration binary: the prefix filter
        // runs that file's tests only (round 23).
        assert!(asked.starts_with("test -p sf-audio --test all -- --ignored census::"));
    }

    #[test]
    fn a_file_that_keeps_its_own_binary_is_addressed_by_its_name() {
        let b = REGISTRY
            .iter()
            .find(|b| b.name() == "lua55_equivalence")
            .unwrap();
        assert_eq!(b.target, Target::OwnTest("lua55_equivalence"));
        assert_eq!(
            cargo_args(b, false).join(" "),
            "test -p sf-scriptapi --test lua55_equivalence -- --ignored \
             --skip every_campaign_map_migrates_to_the_same_state"
        );
    }

    #[test]
    fn a_unit_test_binary_names_its_tests_exactly() {
        let b = REGISTRY.iter().find(|b| b.package == "editor").unwrap();
        assert_eq!(
            cargo_args(b, false).join(" "),
            "test -p editor --bin editor -- --ignored --exact cinematic::parse::tests::shipped_cutscene_scripts_parse"
        );
    }

    #[test]
    fn the_ci_notice_counts_every_registered_test() {
        let total: usize = REGISTRY.iter().map(|b| b.tests.len()).sum();
        let notice = ci_notice();
        assert!(notice
            .first()
            .is_some_and(|l| l.contains(&format!("{total} ignored"))));
        assert_eq!(notice.len(), REGISTRY.len() + 1);
    }

    /// The registry and the sources agree both ways: every registered test is `#[ignore =
    /// "heavy: ..."]` in its file, and no `heavy:` ignore exists that the registry lacks.
    #[test]
    fn registry_matches_the_sources() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut registered = 0usize;
        for b in REGISTRY {
            let text = std::fs::read_to_string(root.join(b.file)).unwrap();
            for t in b.tests.iter().chain(b.deliberate) {
                let short = t.rsplit("::").next().unwrap();
                let at = text
                    .find(&format!("fn {short}("))
                    .unwrap_or_else(|| panic!("{} has no fn {short}", b.file));
                let before = &text[..at];
                let attr = before.rfind("#[test]").unwrap_or(0);
                let attrs = &before[attr..];
                assert!(
                    attrs.contains("#[ignore"),
                    "{} / {short} is not #[ignore]d",
                    b.file
                );
                if b.tests.contains(t) {
                    assert!(
                        attrs.contains("#[ignore = \"heavy:"),
                        "{} / {short}: no `heavy:` reason",
                        b.file
                    );
                    registered += 1;
                }
            }
        }
        let mut found = 0usize;
        let mut stack = vec![root.join("crates"), root.join("apps")];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = e.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().and_then(|x| x.to_str()) == Some("rs") {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    found += text.matches("#[ignore = \"heavy:").count();
                }
            }
        }
        assert_eq!(
            found, registered,
            "a heavy ignore is missing from the registry (or the reverse)"
        );
    }
}
