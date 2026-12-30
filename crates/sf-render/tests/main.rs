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

#[path = "animation.rs"]
mod animation;
#[path = "birds_corpus.rs"]
mod birds_corpus;
#[path = "building_effects_corpus.rs"]
mod building_effects_corpus;
#[path = "building_ground.rs"]
mod building_ground;
#[path = "building_night_lights.rs"]
mod building_night_lights;
#[path = "building_ring_body.rs"]
mod building_ring_body;
#[path = "building_ring_centre.rs"]
mod building_ring_centre;
#[path = "building_warm.rs"]
mod building_warm;
#[path = "buildup_parts.rs"]
mod buildup_parts;
#[path = "camera_path.rs"]
mod camera_path;
#[path = "capture.rs"]
mod capture;
#[path = "capture_corpus.rs"]
mod capture_corpus;
#[path = "climate_corpus.rs"]
mod climate_corpus;
#[path = "cloth_creatures.rs"]
mod cloth_creatures;
#[path = "collapse_decal.rs"]
mod collapse_decal;
#[path = "contact_ground.rs"]
mod contact_ground;
#[path = "corpse_rest.rs"]
mod corpse_rest;
#[path = "crown_bone.rs"]
mod crown_bone;
#[path = "cutscene_camera_t001.rs"]
mod cutscene_camera_t001;
#[path = "cutscene_campaign.rs"]
mod cutscene_campaign;
#[path = "cutscene_cue.rs"]
mod cutscene_cue;
#[path = "decal_depth.rs"]
mod decal_depth;
#[path = "decal_ground.rs"]
mod decal_ground;
#[path = "deposits_corpus.rs"]
mod deposits_corpus;
#[path = "deposits_every_map.rs"]
mod deposits_every_map;
#[path = "drawable_preview.rs"]
mod drawable_preview;
#[path = "dress_corpus.rs"]
mod dress_corpus;
#[path = "effects_corpus.rs"]
mod effects_corpus;
#[path = "effects_coverage.rs"]
mod effects_coverage;
#[path = "effects_dump.rs"]
mod effects_dump;
#[path = "equipment_normals.rs"]
mod equipment_normals;
#[path = "figure_movies.rs"]
mod figure_movies;
#[path = "fogveil_water.rs"]
mod fogveil_water;
#[path = "fonts.rs"]
mod fonts;
#[path = "fonts_languages.rs"]
mod fonts_languages;
#[path = "glare_corpus.rs"]
mod glare_corpus;
#[path = "gpu_skinning.rs"]
mod gpu_skinning;
#[path = "ground_files.rs"]
mod ground_files;
#[path = "lake_kinds_corpus.rs"]
mod lake_kinds_corpus;
#[path = "lava_slot.rs"]
mod lava_slot;
#[path = "live_corpus.rs"]
mod live_corpus;
#[path = "material_emission.rs"]
mod material_emission;
#[path = "material_maps.rs"]
mod material_maps;
#[path = "metal_corpus.rs"]
mod metal_corpus;
#[path = "no_driver_validation.rs"]
mod no_driver_validation;
#[path = "ragdoll.rs"]
mod ragdoll;
#[path = "refract.rs"]
mod refract;
#[path = "review.rs"]
mod review;
#[path = "scale_corpus.rs"]
mod scale_corpus;
#[path = "scene.rs"]
mod scene;
#[path = "scene_effects.rs"]
mod scene_effects;
#[path = "sea_body.rs"]
mod sea_body;
#[path = "shadow_edge.rs"]
mod shadow_edge;
#[path = "shadow_steady.rs"]
mod shadow_steady;
#[path = "skinning.rs"]
mod skinning;
#[path = "spline_cadence.rs"]
mod spline_cadence;
#[path = "spline_camera_residuals.rs"]
mod spline_camera_residuals;
#[path = "spline_corpus.rs"]
mod spline_corpus;
#[path = "spline_last_camera.rs"]
mod spline_last_camera;
#[path = "spline_path.rs"]
mod spline_path;
#[path = "spline_verbs.rs"]
mod spline_verbs;
#[path = "talk_pose.rs"]
mod talk_pose;
#[path = "terrain_blend_corpus.rs"]
mod terrain_blend_corpus;
#[path = "terrain_cells_live.rs"]
mod terrain_cells_live;
#[path = "terrain_ragged.rs"]
mod terrain_ragged;
#[path = "textures.rs"]
mod textures;
#[path = "tuning.rs"]
mod tuning;
#[path = "ui_present.rs"]
mod ui_present;
#[path = "unit_look.rs"]
mod unit_look;
#[path = "video_pixels.rs"]
mod video_pixels;
#[path = "video_present.rs"]
mod video_present;
#[path = "vram_soak.rs"]
mod vram_soak;
#[path = "walk_clip.rs"]
mod walk_clip;
#[path = "walk_group_movies.rs"]
mod walk_group_movies;
#[path = "window.rs"]
mod window;
#[path = "work_clips_race.rs"]
mod work_clips_race;
#[path = "work_pose_o5_25.rs"]
mod work_pose_o5_25;
#[path = "worker_clips_r66.rs"]
mod worker_clips_r66;
#[path = "worker_dress.rs"]
mod worker_dress;
