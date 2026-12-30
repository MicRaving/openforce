// SPDX-License-Identifier: GPL-3.0-or-later
//! The terrain editor (`docs/EDITOR-PLAN.md` §4.1, M-E1): an opened `.map`, its editable height
//! field, the brushes, the undo history, the 3D viewport and the play-in-game launch.
//!
//! # What owns what
//!
//! * [`map::OpenMap`] — the source file's bytes (the writer needs them, `sf_map::MapWriter`),
//!   the parsed document, the height field the height brush edits, the tile layer the paint brush
//!   edits and the starting-buildings list. It is the only place that writes a `.map`.
//! * [`brush`] — the four height brushes (raise, lower, smooth, flatten), their size and strength,
//!   and the cells one stroke touches. Pure arithmetic over a height field: no I/O, no GPU.
//! * [`paint`] — tile painting: the same disc, the tile id, the tile history, and the blend rules
//!   that decide what a painted cell looks like.
//! * [`passability`] — the passability grid (`MAP-01-08`), the map's tile table, and the colours
//!   the overlay and the legend use.
//! * [`lint`] — the map checks: unreachable regions, placements on blocked cells, heights outside
//!   the editor range.
//! * [`startbuildings`] — chunk `0xB`: the starting-buildings list (versions 1..3, RTS-01-41),
//!   edited in the panel and written by the map's save.
//! * [`water`] — chunk `0x28`: the map's water sources, their depth (the level of a body is its
//!   seed's ground plus its depth, MAP-01-10), the flood that draws them and the depth edits'
//!   history.
//! * [`climate`] — chunk `0x1F40`: the map's weather type and the shipped sky, fog and light
//!   tables the viewport previews it with (RENDER-03-14).
//! * [`minimap`] — chunk `0x35`: the map's `128 × 128` overview raster, kept with its labels; the
//!   panel regenerates it from the tiles and the map's ground colours and a save writes it only
//!   then (never on a plain edit).
//! * [`history`] — the undo/redo stacks of strokes, each a list of `(cell, before, after)`.
//! * [`scene`] — the viewport's scene: the map's ground with the game's own ground textures
//!   (`sf_render::terrain_blend::tile_mix`), its water and its map objects, drawn by the game's
//!   renderer through an orbit camera the editor owns. The passability overlay is one extra mesh
//!   over that ground.
//! * [`overlay`] — the tiling view's palette and legend: each cell's tile type as a colour.
//! * [`panels`] — the Map tab's inspector content: the active tool's settings, the map-wide
//!   settings and the floating minimap's picture (UX-15; they were `ui`'s panels while the right
//!   bar kept them folded).
//! * [`tool_strip`] — the tools as one column of icon buttons over the viewport, with their keys
//!   (UX-15): Select, Sculpt, Paint, Water, Measure, Place, Start points, Portals.
//! * [`tilenames`] — human-readable names for tile ids and the grounds they are made of (the
//!   texture block's own kind word, MAP-01-11), used by the picker and the legends.
//! * [`play`] — the "Play" button: the game launched on the saved map, and the previous instance
//!   killed.
//!
//! # The height bound (provisional)
//!
//! A height is a `u16` in the engine's height units. The corpus spans `0..=24_766` over 43.7 M
//! cells (`sf-map`'s writer, `crates/sf-map/src/writer.rs`), and nothing in the format or the
//! corpus says a tighter ceiling is required. The editor clamps every brush result to
//! [`HEIGHT_MIN`]`..=`[`HEIGHT_MAX`] — the corpus range — so a stroke can never write a map the
//! writer would have to refuse, and the clamp is recorded here as **provisional**: the engine's
//! own editor limit is not decoded. A height of 0 is the map's void (the renderer draws it as the
//! sea's floor), so the brush can lower ground to 0 but the clamp keeps the value in range.

pub mod brush;
pub mod brush_overlay;
pub mod camera;
pub mod climate;
pub mod history;
pub mod lint;
pub mod map;
pub mod minimap;
pub mod new_map;
pub mod overlay;
pub mod paint;
pub mod panels;
pub mod passability;
pub mod play;
pub mod protect;
pub mod refusal_overlay;
pub mod scene;
pub mod startbuildings;
pub mod tilenames;
pub mod tool_strip;
pub mod ui;
pub mod water;

/// The lowest height a brush writes: the corpus minimum (a void cell).
pub const HEIGHT_MIN: u16 = 0;
/// The highest height a brush writes: the corpus maximum, `24_766` (`sf-map`'s corpus survey).
/// **Provisional**: the engine's editor limit is not decoded.
pub const HEIGHT_MAX: u16 = 24_766;
