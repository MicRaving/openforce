// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-render — the renderer skeleton (WP-11).
//!
//! Layer 4 (`docs/ARCHITECTURE.md` §2): it reads the asset readers (layer 2), the map's typed
//! views (layer 2) and the game world (layer 3, read-only), and it never writes game state.
//! The GPU work sits behind [`gpu::RenderBackend`] so the layer above talks to an abstraction
//! and a second backend stays possible (D5's consequence).
//!
//! # The scope the owner fixed (D19, `docs/PARITY.md` §4)
//!
//! * **models must draw correctly** — real `.msb`/`.msh` geometry, materials and textures with
//!   the right submesh/triangle/material counts and the right placement from the map data;
//! * **animations must play correctly** — the right `.bob` animation on the right figure at the
//!   right frame for a given tick (1 raw unit = 1 s), with the `.bor`/`.bsi` skeleton applied;
//! * **effects are free** — particles, fog, the lighting model and post are outside the P axis.
//!
//! # Headless-safe by construction
//!
//! No GPU device is needed to build this crate, to run its tests, or to **load a scene**: the
//! scene is CPU data ([`scene`]) and the tests assert on it device-lessly. A device is created
//! only by [`capture`] and by [`window`], and only when one exists.
//!
//! # The windowed front is verifiable ([`window`])
//!
//! A window cannot be looked at by a test, so the front is built on a **bounded** run: draw N
//! frames through the render path and write the last through the same capture contract, so a
//! test can assert the windowed path's frame carries the same metadata as the offscreen capture
//! at the same tick and camera. A window that cannot be created falls back to that path and
//! reports why.
//!
//! # The P-axis review sheet ([`review`])
//!
//! Named scenes at named ticks and cameras, each with its metadata sidecar, laid out for
//! side-by-side comparison against the owner's retail screenshots, with the tier
//! (`docs/PARITY.md` §4) and the stated tolerance recorded and the retail side a fill-in.

pub mod ambient;
pub mod anim;
pub mod anim_events;
pub mod ao;
pub mod art;
pub mod birds;
pub mod black_sheet;
pub mod bloom;
pub mod building_effects;
pub mod building_flag;
pub mod buildup;
pub mod camera;
pub mod camera_path;
pub mod capture;
pub mod carried_clip;
pub mod classic;
pub mod cloth;
pub mod clouds;
pub mod collapse;
pub mod cooked_mesh;
pub mod curated;
pub mod cutout;
pub mod cutscene;
pub mod cutscene_camera;
pub mod devtweak;
pub mod effects;
pub mod environment;
pub mod error;
pub mod face_head;
pub mod face_morph;
pub mod figure_anim;
pub mod figure_colour;
pub mod figure_fx;
pub mod figure_look;
pub mod figure_model;
pub mod figure_motion;
pub mod fluid;
pub mod fogveil;
pub mod font;
pub mod foot_shapes;
pub mod gpu;
pub mod ground_array;
pub mod ground_bake;
pub mod ground_bc7;
pub mod ground_marks;
pub mod ground_normals;
pub mod hd_models;
pub mod hero_preview;
pub mod hud;
pub mod lake_wave;
pub mod layer_fix;
pub mod lighting;
pub mod live;
pub mod live_window;
pub mod marks;
pub mod math;
pub mod mip_fill;
pub mod monument;
pub mod motion_spline;
mod movie_consts;
pub mod movie_library;
pub mod objects;
pub mod orchestra;
pub mod panel;
pub mod perf;
pub mod post_aa;
pub mod precip;
pub mod quality;
pub mod refract;
pub mod review;
pub mod scene;
pub mod shaders;
pub mod shadow_motion;
pub mod shafts;
pub mod skinning;
pub mod std_camera;
pub mod terrain;
pub mod terrain_blend;
pub mod terrain_overlay;
pub mod texprep;
pub mod texture_source;
pub mod tile_climate;
pub mod trails;
pub mod ui_window;
pub mod video;
pub mod vram;
pub mod walk;
pub mod walk_cycles;
pub mod water;
pub mod weather;
pub mod wetness;
pub mod wind;
pub mod wind_schedule;
pub mod window;
pub mod work_pose;
pub mod xbloom;
pub mod xlight;
pub mod xscreen;
pub mod xtune;
pub mod xvolume;
pub mod xwindows;

pub use anim::{
    AnimTrack, Animation, AnimationBinding, Frame, LocalPose, Pose, ANIMATION_BINDING_NOTE,
    DEFAULT_TICKS_PER_SECOND,
};
pub use art::{Art, Attachment, CarryArt, HeroLook, Mount, Recipe, TextureStats};
pub use camera::{Camera, CameraSpec, DEFAULT_FOV_Y_DEGREES};
pub use camera_path::{
    progress, Accepted, CameraCue, CameraProgram, CameraWindow, CueBody, FigureAnchors,
    FlightSample, NoAnchors, Target, DEFAULT_FRAME_RATE, MAX_CUES, MAX_FRAME_RATE, REFUSED_VERBS,
};
pub use capture::{
    capture_scene, write_capture, write_png, CaptureMetadata, CaptureOutcome, CaptureRequest,
    CaptureResult, CaptureWrite, CAPTURE_METADATA_SCHEMA,
};
pub use cutscene::CutsceneCue;
pub use error::{err, path_err, Error, ErrorKind, RenderError, R};
pub use figure_anim::{
    blend_seconds, clip_for_cast, clip_for_job, clip_time, ease_heading, heading_of_direction,
    idle_special_sound, idle_variant, job_loop_sound, job_work_sound, low_life_walk, nothing_clip,
    ranged_release_sound, smith_work_sound, CastChain, ClipClock, ClipKind, Crossfade, Grip,
    IdlePick, JobLoopSound, MovieChoice, MovieSeeds, WorkJobSound,
};
pub use figure_model::{rest_point, BoneLookup, FigureModel, RestPose};
pub use font::{BarRow, FontTable, Glyph, InkBox, TextMetrics};
pub use gpu::{anisotropy_in_effect, mirror_half, set_anisotropy, set_mirror_half};
pub use gpu::{
    BackendKind, Frame as GpuFrame, GpuContext, GpuRenderer, GroundGrowth, HdrEncoding, HdrLevels,
    HdrOutput, HdrPresent, RenderBackend, SurfaceSetup, WgpuBackend, HDR_PRESENT_WGSL,
    HDR_SURFACES, SCRGB_WHITE_NITS,
};
pub use hero_preview::HeroPreview;
pub use hud::{
    hud_layout, hud_layout_with_step, label_colour, refuse_drift, run_ui,
    ui_drift_tolerance_seconds, FontAtlas, HudLayout, HudLine, HudMetrics, MarkerLabel, Minimap,
    MinimapMarker, MinimapReport, PanelRequest, Rect, Surface, UiCaptureMetadata, UiCaptureRequest,
    UiCaptureResult, UiRunReport, UiRunRequest, NOT_IN_SLICE, UI_CAPTURE_SCHEMA,
};
pub use lighting::{
    bounce_enabled, lighting_mode, night_gain_at, LightingMode, Lightmap, LightmapParams,
    SceneLight, GROUND_ALBEDO, MODERN_BOUNCE, MODERN_MOON_GAIN, MODERN_NIGHT_GAIN, MODERN_SUN_GAIN,
};
pub use live::{
    build_live_scene, build_live_scene_with, drawn_position, figure_transform, ground_transform,
    height_grid, hidden_transform, interpolated_position, render_live_offscreen,
    render_live_offscreen_lit, render_live_offscreen_with, tile_colour, tile_texture_slot, LiveArt,
    LiveBanner, LiveFigure, LiveScene, MeshUpdate, RetierJob, RetierReport, RetierResult,
    TextureChange,
};
pub use live_window::{
    forget_temporal_state_before_next_frame, frame_log_app, frame_tick_budget, hand_over_to_player,
    hardware_cursor, hdr_setting, late_poses, request_window, resize_harness_window, run_live,
    scenario_camera, set_frame_tick_budget, set_hdr, set_late_poses, set_scenario_view,
    thumbnail_before_ui, window_request, CursorImage, ImagePatch, LiveApp, LiveButton, LiveEvent,
    LiveFrame, LiveKey, LiveReport, PointerLock, VeilSource, WindowMode, WindowRequest,
};
pub use math::{Mat4, Quat, Vec3};
pub use motion_spline::{
    CutRecord, SplineBuilder, SplineLook, SplinePath, SplineSpeed, SplineView, SplineWaypoint,
    ARC_CHORDS, LOOK_AHEAD_SECONDS, MAX_REPLAY_FRAMES, MIN_POINTS, REFUSED_SPLINE_VERBS,
};
pub use panel::{
    cut_to_width, draw_panel, panel_layout, panel_layout_with_step, Panel, PanelLayout, PanelRow,
    MAX_PANEL_ROWS, PANEL_CUT_MARK, PANEL_PAD,
};
pub use review::{
    assemble_sheet, parse_sheet_spec, render_sheet, render_sheet_markdown, validate_spec,
    ReviewSheetSpec, SheetEntry, SheetEntryResult, SheetReport, SheetTier, Tolerance,
    REVIEW_SHEET_SCHEMA,
};
pub use scene::{
    build_scene, world_from_map_file, Environment, FigureAssets, Material, Mesh, MeshSource, Node,
    NodeKind, Scene, SceneBuildOptions, SceneContent, SceneStats, Shading, Skeleton, SkeletonBone,
    SkinBinding, SkinVertex, Specular, SubMeshRange, TextureData, TexturePixels, Vertex, WaterBody,
    VERTEX_BYTES,
};
pub use std_camera::{
    horizontal_fov, pick_terrain, ray_vs_heightfield, to_render, HeightGrid, HeroPose, StdCamera,
    View, ZoomOutcome,
};
pub use terrain::{
    contact_map, grid_quad_indices, ground_band, ground_options, set_ground_band,
    set_ground_options, terrain_mesh_from_height_field, ContactPatch, ContactShape, GroundBand,
    GroundOptions, TerrainScale, CONTACT_DEPTH, CONTACT_REACH, CONTACT_TEXELS_PER_CELL, SLOPE_HI,
    SLOPE_LO,
};
/// The terrain surface (its agent reads it back for the water's plane selection); public from
/// RENDER-01-23's field own rule (its `Scene` field carries it).
pub use terrain_blend::{CellPaint, TerrainSurface};
pub use ui_window::{
    compare_frames, refuse_unequal, run_ui_presented, run_ui_windowed, FrameComparison, HudLayer,
    MarksLayer, MenuLayer, PresentationReport, UiPresenter, NOT_PRESENTED, UI_PRESENTATION_SCHEMA,
    UI_PRESENT_SHADER_WGSL,
};
pub use video::{
    bt601_limited_rgb, captured_mean_luma, decode_stream, drift_tolerance_seconds, on_main_thread,
    run_video_bounded, run_video_windowed, write_video_capture, DecodedVideo, VideoCaptureMetadata,
    VideoCaptureRequest, VideoCaptureResult, VideoFrame, VideoPresenter, VideoRunReport,
    VideoRunRequest, YuvFrame, VIDEO_CAPTURE_SCHEMA, VIDEO_SHADER_WGSL,
};
pub use wind::{gush, gush_cell, reset as wind_reset, set_wind_override, WindOverride};
pub use window::{
    run_bounded, run_windowed, BoundedCapture, RunReport, WindowOptions, WindowRunRequest,
};
