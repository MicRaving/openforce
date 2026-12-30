// SPDX-License-Identifier: GPL-3.0-or-later
//! The terrain editor's state and its panels: the map, the tools, the history, the viewport and
//! the play button.
//!
//! This module is pure state and `egui` drawing, like the shell's [`crate::app`]: it never
//! touches the GPU or the window. The shell ([`crate::shell`]) draws the viewport's scene between
//! the panels and reads [`TerrainEditor::take_wanted`] to know what to draw.
//!
//! # The panels are free functions (WP-E-r55)
//!
//! The shell owns every panel; this module only fills them, so its views are plain functions over
//! the state, in the shell's contract:
//!
//! * [`viewport`] — the centre: the 3-D map, its input (right-drag turns about the ground point
//!   under the cursor, middle-drag moves the map by exactly the dragged path, the wheel zooms, a
//!   left drag carries the active tool) and the rectangle the scene is drawn into.
//! * [`minimap_in`] — the floating minimap: the map's picture, the camera's footprint drawn on it,
//!   a click names the cell the camera should jump to.
//!
//! The tool settings and the map-wide settings live in [`super::panels`] (UX-15 moved them out of
//! this file when the right bar's *Map painting* fold became the inspector), the strip that picks
//! the tool in [`super::tool_strip`], and the Map tab's layout in [`crate::ui::map_tab`].
//!
//! # The tools
//!
//! Four click tools share the viewport ([`Tool`]): the **height** brush (raise, lower, smooth,
//! flatten), the **tile paint** brush (a tile id from the map's own table, chunk 3, or a ground
//! type in the textured view), the **water** tool (chunk `0x28`: a click selects the body whose
//! water it lands on and the panel sets its level) and **measure** (two clicks, the walk distance;
//! nothing changes). Select, Place, Start points and Portals are the tool strip's own
//! ([`super::tool_strip::MapTool`]).
//!
//! The map's **starting buildings** (chunk `0xB`, RTS-01-41) are not a terrain tool: they are
//! ordinary placements of the Buildings palette (`crate::place`), whose icon grid places, moves,
//! turns and deletes them, and whose left-bar details show the owner, the race and the angle
//! (owner, 2026-11-09). A save still writes the whole list through
//! [`super::startbuildings::StartBuildingList`], exactly as before.
//!
//! Undo and redo follow the **last edit**, whatever tool made it: the three histories (heights,
//! tiles, water levels) record the order in which they took a stroke, so Ctrl+Z walks the map's
//! edits across tools instead of following the active one.
//!
//! # The overlays and the lint
//!
//! The **passability** overlay ([`OverlayMode::Passability`]) draws the passability grid
//! (`terrain::passability`) over the ground: the scene adds one mesh with a tinted quad per
//! non-open cell ([`super::scene::build_with_passability`], which the shell picks when the mode
//! is on), and the panel shows the counts, the legend and a minimap. The **lint** panel runs
//! `terrain::lint` on the open map, lists its findings, and a click moves the camera to the
//! issue's cell.
//!
//! # The climate and the minimap
//!
//! The **climate** combo (chunk `0x1F40`) lights the viewport with the map's own weather type or
//! a shipped type the author picks ([`super::climate`]); the **minimap** section regenerates the
//! map's `0x35` overview raster from the edited heights and tiles and shows the picture a save
//! will write ([`super::minimap`]).
//!
//! # Input
//!
//! The panels own the input: a right drag turns about the ground point under the pointer, a
//! middle drag moves the map so that the grabbed point stays under the pointer, the wheel zooms
//! and a left drag carries the active tool. The shell only supplies the rectangle and carries out
//! what the editor asks for: re-upload the ground under a stroke, rebuild the scene, save, play.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use egui::Rect;

use crate::terrain::brush::{self, Brush, CellChange, Heights};
use crate::terrain::camera::OrbitCamera;
use crate::terrain::climate;
use crate::terrain::history::History;
use crate::terrain::lint::{self, LintReport};
use crate::terrain::map::OpenMap;
use crate::terrain::minimap;
use crate::terrain::paint::{self, PaintBrush, TileChange, TileHistory};
use crate::terrain::passability::{PassabilityGrid, TileTable};
use crate::terrain::protect::{self, Anchors};
use crate::terrain::scene::SceneReport;
use crate::terrain::tilenames::TileNames;
use crate::terrain::water::{self, WaterEdit, WaterHistory};
use sf_render::math::Vec3;
use sf_render::std_camera::HeightGrid;

// The tool settings, the map-wide settings and the ground picker moved to `terrain::panels` when
// the right bar's "Map painting" fold became the inspector (UX-15). The public names stay here, so
// the tests and the pickers keep their paths.
use super::panels::minimap_difference;
#[allow(unused_imports)]
pub use super::panels::{ground_matches, ground_tile, GROUND_TILE_PX, SWATCH_PX};

/// What the viewport should draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// The map as the game draws it: the ground's own textures, the water, the objects.
    Textured,
    /// Each cell's tile type as a flat colour, with a legend.
    Tiles,
}

/// The click tool the viewport carries out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// The height brushes.
    #[default]
    Height,
    /// The tile brush: a tile id from the map's table.
    Paint,
    /// The water: a click selects a body, the panel sets its level.
    Water,
    /// Measure: a click marks one end, the next click the other, and the viewport shows the
    /// distance (UX-15). It changes nothing on the map.
    Measure,
}

impl Tool {
    /// Every ground tool, in the tool strip's order (Select, Place, the start points and the
    /// portals are [`crate::terrain::tool_strip::MapTool`]s, not terrain tools).
    #[cfg_attr(not(test), allow(dead_code))]
    pub const ALL: [Tool; 4] = [Tool::Height, Tool::Paint, Tool::Water, Tool::Measure];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Height => "Sculpt",
            Tool::Paint => "Paint",
            Tool::Water => "Water",
            Tool::Measure => "Measure",
        }
    }

    /// The tool's one-line explanation (hover text and the inspector's caption).
    pub fn hint(self) -> &'static str {
        match self {
            Tool::Height => "Raise, lower, smooth or flatten the ground with a round brush",
            Tool::Paint => "Paint a ground type (grass, rock, sand ...) with a round brush",
            Tool::Water => "Click dry ground to add water, click water to select and change it",
            Tool::Measure => {
                "Click one cell and then another: the viewport shows how many 8-way steps \
                 apart they are (one cell is the grid's unit)"
            }
        }
    }
}

/// The overlay drawn over the ground.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlayMode {
    /// No overlay.
    #[default]
    None,
    /// The passability grid, tinted per reason.
    Passability,
}

impl OverlayMode {
    pub fn label(self) -> &'static str {
        match self {
            OverlayMode::None => "None",
            OverlayMode::Passability => "Passability",
        }
    }
}

/// The editor's commitment for this frame: what the shell must do after the panels drew.
#[derive(Clone, Debug, Default)]
pub struct Wanted {
    /// The map's scene must be (re)built: a map was opened, the view mode or the overlay changed,
    /// or a paint stroke changed the ground's tiles.
    pub rebuild_scene: bool,
    /// The ground moved under the brush: re-upload these cells' vertices.
    pub ground_cells: Vec<(u16, u16)>,
    /// The water surface changed (a water edit, an undo of one, or a height stroke under a lake):
    /// replace the water mesh on the renderer, no scene rebuild (r70).
    pub water_mesh: bool,
}

/// Which map history took the last edit (the undo journal's key, WP-E-r55).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// A height stroke.
    Heights,
    /// A tile stroke.
    Tiles,
    /// A water body's depth.
    Water,
}

impl EditKind {
    /// The word the status line and the panels use.
    pub fn label(self) -> &'static str {
        match self {
            EditKind::Heights => "Heights",
            EditKind::Tiles => "Tiles",
            EditKind::Water => "Water",
        }
    }
}

/// What the viewport panel did this frame.
#[derive(Clone, Copy, Debug)]
pub struct ViewportResponse {
    /// The rectangle the 3-D scene is drawn into, in points (egui's own coordinates). The shell
    /// reads it for its scissor and its picking; [`viewport`] also stores it in
    /// [`TerrainEditor::viewport_rect`].
    #[allow(dead_code)]
    pub rect: Rect,
    /// The camera moved (a drag, a wheel zoom or a scripted jump).
    pub camera_moved: bool,
    /// The active tool changed the map this frame.
    pub edited: bool,
}

impl ViewportResponse {
    /// A response for the rectangle `rect`, nothing yet done.
    pub fn new(rect: Rect) -> Self {
        Self {
            rect,
            camera_moved: false,
            edited: false,
        }
    }

    /// Whether the frame did anything the shell must answer (a redraw or an undo-journal entry).
    #[allow(dead_code)]
    pub fn touched(self) -> bool {
        self.camera_moved || self.edited
    }
}

/// Which camera drag is in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    Orbit,
    Pan,
    Brush,
}

/// One water body as the panel lists it (see [`crate::terrain::water`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaterBodyInfo {
    /// The body's seed cell.
    pub seed: (u16, u16),
    /// The seed's depth above its ground.
    pub depth: u16,
    /// The surface height: the seed's ground plus the depth.
    pub level: u32,
    /// The cells the body floods.
    pub cells: usize,
    /// How many of them are deep water (blocked, MAP-01-08).
    pub deep: usize,
    /// Buildings, portals and start points standing in the water (a level that would put one
    /// there is refused; a height stroke can still do it, so the panel warns).
    pub covered_fixed: usize,
    /// Objects and units standing in the water.
    pub covered_loose: usize,
}

/// The terrain editor's whole state.
pub struct TerrainEditor {
    /// The open map, if any.
    pub map: Option<OpenMap>,
    /// The orbit camera over the map.
    pub camera: OrbitCamera,
    /// The height brush's settings.
    pub brush: Brush,
    /// The height undo history.
    pub history: History,
    /// What the viewport shows.
    pub mode: ViewMode,
    /// The click tool.
    pub tool: Tool,
    /// The paint brush's tile and radius.
    pub paint: PaintBrush,
    /// The map's tile table (chunk 3), read once at open.
    pub tile_table: Option<TileTable>,
    /// The tile undo history.
    pub paint_history: TileHistory,
    /// The water levels' undo history.
    pub water_history: WaterHistory,
    /// The kinds of the map histories' entries in the order they were taken (the last edit is
    /// last, [`TerrainEditor::undo`]'s target).
    edits: Vec<EditKind>,
    /// The kinds undone and waiting for [`TerrainEditor::redo`], most recent last.
    undone: Vec<EditKind>,
    /// The project-wide History's hook (UX-06): one named step per committed map edit, drained by
    /// the shell ([`crate::ui::history`]).
    pub steps: crate::ui::history::Hook,
    /// The map's tile and ground names (`terrain::tilenames`), rebuilt when the art opens.
    pub tile_names: Option<TileNames>,
    /// Whether [`TerrainEditor::tile_names`] was built with the install's art open.
    names_with_art: bool,
    /// The ground swatches the textured view's picker shows, per material row.
    pub(crate) swatches: BTreeMap<u8, egui::TextureHandle>,
    /// The textured view's ground search: a name, a ground row or a tile id (`terrain::ui`'s
    /// picker's own filter).
    pub ground_search: String,
    /// The left bar's picture of the map, and the key it was made from.
    pub(crate) minimap_picture: Option<egui::TextureHandle>,
    pub(crate) minimap_key: Option<(u16, usize, u64)>,
    /// A picture regeneration was asked for: the next frame rebuilds the raster.
    pub(crate) minimap_stamp: u64,
    /// Whether the map changed in this frame (the panels' own edits; a stroke sets it too).
    pub(crate) edited_frame: bool,
    /// The tool the inspector's sections were last laid out with (the strip's pick), so the panel
    /// author just picked opens by itself (the palette must be visible when painting starts).
    pub(crate) panel_tool: Option<Tool>,
    /// The author let the active tool go (a second click on it): the tool's settings stay
    /// open, but the click on the map selects and moves map elements again.
    pub tool_released: bool,
    /// The placement tool owns the pointer this frame (a held type, a selected record, or the
    /// ground tools folded away): a left drag then moves the selection and never sculpts.
    pub pointer_taken: bool,
    /// The selected water body.
    pub selected_water: Option<usize>,
    /// The water bodies of the map as it now stands (the panel's list and the click's targets).
    pub water_bodies: Vec<WaterBodyInfo>,
    /// Whether [`TerrainEditor::water_bodies`] must be rebuilt (a height stroke or a depth edit).
    water_stale: bool,
    /// The flooded cells of each body, kept with [`TerrainEditor::water_bodies`] so a click and a
    /// seed check read them instead of flooding the whole map again (r70).
    water_flood: Vec<Option<water::FloodedBody>>,
    /// The placed things' cells, read once per stroke (a paint step must not scan the document).
    stroke_anchors: Option<Anchors>,
    /// Cells the current paint stroke refused to turn into void (a placed thing stands on them).
    paint_refused: usize,
    /// The cells the last refusal marks in red, and until when (r70, [`super::refusal_overlay`]).
    refused_marks: Vec<(u16, u16)>,
    refused_until: Option<std::time::Instant>,
    /// Bumped whenever the marks change or run out, so the shell writes them only then.
    refused_version: u64,
    /// The depth the panel's field shows while it is dragged; written on release (r70: one
    /// scene rebuild per edit, not one per frame).
    pub(crate) water_draft: Option<(usize, u16)>,
    /// The generated minimap the panel shows after a check (`None` before it).
    pub(crate) minimap_preview: Option<egui::TextureHandle>,
    /// The map's stored minimap raster, drawn beside the generated one.
    pub(crate) minimap_stored: Option<egui::TextureHandle>,
    /// Which colour rule the minimap button uses.
    pub minimap_rule: minimap::MinimapRule,
    /// The overlay over the ground.
    pub overlay: OverlayMode,
    /// Whether the lint's findings are marked on the ground (UX-15: amber diamonds at their
    /// cells, drawn over the viewport; the findings themselves live in the Problems dock).
    pub show_lint: bool,
    /// The climate the viewport draws (the map's own type or a previewed one).
    pub climate: climate::ClimateChoice,
    /// The passability grid of the map as it now stands (unsaved tiles included).
    pub passability: Option<PassabilityGrid>,
    /// The last lint run.
    pub lint: Option<LintReport>,
    /// Whether the map changed since the last lint run.
    pub lint_stale: bool,
    /// The selected starting-building row, for the scene's highlight. The list itself belongs to
    /// the Buildings palette now (owner, 2026-11-09); the shell sets this from
    /// [`crate::place::Selection::Building`].
    pub selected_building: Option<usize>,
    /// The selected lint row.
    pub selected_issue: Option<usize>,
    /// The cell under the pointer, when the pointer is over the viewport.
    pub hover: Option<(u16, u16)>,
    /// The cell a scripted run draws the brush's footprint at: a capture has no pointer, so the
    /// preview would never show. A real hover wins over it (`terrain:hover=X,Y`).
    scripted_hover: Option<(u16, u16)>,
    /// The viewport's rectangle in points, as the last frame laid it out.
    pub viewport_rect: Option<Rect>,
    /// The last thing the editor did, for the status line.
    pub notice: Option<String>,
    /// Why the passability analysis refused, when it did.
    pub passability_note: Option<String>,
    /// The scene's report, for the panel (the side, the grounds, the water).
    pub scene_report: Option<SceneReport>,
    /// The map's file in the project folder (the last save; Play launches it).
    pub saved_path: Option<PathBuf>,
    /// The install the game is launched with (`SPELLFORCE_INSTALL`, or the map's own tree found
    /// beside the source).
    pub install: Option<PathBuf>,
    /// The last Play line for the panel (the shell sets it).
    pub play_line: Option<String>,
    /// The install's art, opened once by the shell and kept across scene rebuilds (the editor
    /// lives on the window's one thread, so a plain `Rc` is the right handle).
    pub art: Option<std::rc::Rc<sf_render::Art>>,
    /// The minimap texture, rebuilt when the grid changes.
    pub(crate) passability_texture: Option<egui::TextureHandle>,
    /// The water body a "Place a body" armed: the next ground click adds one with this depth and
    /// `kind` byte.
    pending_water: Option<(u16, u8)>,
    /// The depth the panel gives a placed water body (its level is the seed's ground plus this).
    pub new_water_depth: u16,
    /// The `kind` byte a placed body carries (not decoded, MAP-01-10): kept as the author sets it.
    pub new_water_kind: u8,
    /// The cell the current stroke started on.
    stroke_start: Option<(u16, u16)>,
    /// The height cells the current stroke changed so far.
    stroke: Vec<CellChange>,
    /// The tile cells of the current paint stroke, per step.
    paint_steps: Vec<Vec<TileChange>>,
    /// The flatten brush's target height for this stroke.
    flatten_to: u16,
    /// What the shell must do after this frame.
    pub(crate) want: Wanted,
    /// The drag in progress.
    drag: Option<Drag>,
    /// The ground point the camera drag grabbed at the press (renderer space), if the press ray
    /// hit the ground; the exact pan and rotation keep it under the pointer.
    drag_pivot: Option<Vec3>,
    /// The viewport pixel the camera drag started at (the pivot's pixel while it turns).
    drag_press: Option<egui::Pos2>,
    /// The pointer's position in the last frame (the drag deltas).
    last_pointer: Option<egui::Pos2>,
    /// The measure tool's two ends (UX-15): the first click marks the start, every later click the
    /// end. `None` until the first click; nothing on the map changes.
    pub measure: Option<((u16, u16), (u16, u16))>,
}

impl Default for TerrainEditor {
    fn default() -> Self {
        Self::new()
    }
}

impl TerrainEditor {
    pub fn new() -> Self {
        Self {
            map: None,
            camera: OrbitCamera::over_map(256),
            brush: Brush::default(),
            history: History::new(),
            mode: ViewMode::Textured,
            tool: Tool::default(),
            paint: PaintBrush::default(),
            tile_table: None,
            paint_history: TileHistory::new(),
            water_history: WaterHistory::new(),
            edits: Vec::new(),
            undone: Vec::new(),
            steps: crate::ui::history::Hook::new(),
            tile_names: None,
            names_with_art: false,
            swatches: BTreeMap::new(),
            ground_search: String::new(),
            minimap_picture: None,
            minimap_key: None,
            minimap_stamp: 0,
            edited_frame: false,
            panel_tool: None,
            tool_released: false,
            pointer_taken: false,
            selected_water: None,
            water_bodies: Vec::new(),
            water_stale: true,
            water_flood: Vec::new(),
            stroke_anchors: None,
            paint_refused: 0,
            water_draft: None,
            refused_marks: Vec::new(),
            refused_until: None,
            refused_version: 0,
            minimap_preview: None,
            minimap_stored: None,
            minimap_rule: minimap::MinimapRule::default(),
            overlay: OverlayMode::default(),
            show_lint: false,
            climate: climate::ClimateChoice::Map,
            passability: None,
            lint: None,
            lint_stale: false,
            selected_building: None,
            selected_issue: None,
            hover: None,
            scripted_hover: None,
            viewport_rect: None,
            notice: None,
            passability_note: None,
            scene_report: None,
            saved_path: None,
            install: std::env::var_os("SPELLFORCE_INSTALL")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            play_line: None,
            art: None,
            passability_texture: None,
            pending_water: None,
            new_water_depth: 50,
            new_water_kind: 0,
            stroke_start: None,
            stroke: Vec::new(),
            paint_steps: Vec::new(),
            flatten_to: 0,
            want: Wanted::default(),
            drag: None,
            drag_pivot: None,
            drag_press: None,
            last_pointer: None,
            measure: None,
        }
    }

    /// Open a map: read it, put the camera over it and ask for its scene.
    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        let map = OpenMap::open(path).map_err(|e| e.to_string())?;
        self.camera = OrbitCamera::over_map(map.side());
        // A map opens on Select (UX-15): the first click picks an element and never paints the
        // ground the author has not asked to change.
        self.tool_released = true;
        let (lo, hi) = map.height_range();
        let middle = f32::from(map.side()) * 0.5;
        self.camera.look_at_cell(middle, middle, lo / 2 + hi / 2);
        self.notice = Some(format!("Opened {}", map.summary()));
        self.history.clear();
        self.edits.clear();
        self.undone.clear();
        self.steps.take();
        self.stroke.clear();
        self.stroke_start = None;
        self.paint_steps.clear();
        self.paint_history.clear();
        self.water_history.clear();
        self.selected_water = None;
        self.water_bodies.clear();
        self.water_flood.clear();
        self.water_draft = None;
        self.stroke_anchors = None;
        self.water_stale = true;
        self.minimap_preview = None;
        self.minimap_stored = None;
        self.saved_path = None;
        self.play_line = None;
        self.tool = Tool::Height;
        self.overlay = OverlayMode::None;
        self.climate = climate::ClimateChoice::Map;
        self.passability = None;
        self.passability_note = None;
        self.passability_texture = None;
        self.lint = None;
        self.lint_stale = false;
        self.selected_building = None;
        self.selected_issue = None;
        self.pending_water = None;
        self.scripted_hover = None;
        // The install beside the map's own tree (a corpus map under `game_data/unpacked`). A
        // packed install has no `pak/` folder: `base.ofpak` makes it an install too.
        if self.install.is_none() {
            self.install = path
                .ancestors()
                .skip(1)
                .find_map(|a| {
                    let shard = a.join("gamefiles_shard");
                    sf_install::is_install(&shard).then_some(shard)
                })
                .or_else(|| {
                    path.ancestors()
                        .skip(1)
                        .find(|a| sf_install::is_install(a))
                        .map(Path::to_path_buf)
                });
        }
        self.tile_table = TileTable::from_document(map.document());
        self.tile_names = Some(TileNames::build(map.document(), self.art.as_deref()));
        self.names_with_art = self.art.is_some();
        self.swatches.clear();
        self.ground_search.clear();
        self.minimap_picture = None;
        self.minimap_key = None;
        self.minimap_stamp = self.minimap_stamp.wrapping_add(1);
        self.edited_frame = false;
        self.panel_tool = None;
        self.drag = None;
        self.drag_pivot = None;
        self.drag_press = None;
        self.map = Some(map);
        self.want.rebuild_scene = true;
        // The water list now, so the first scene's signature already carries it: filled later it
        // changed the signature and built the whole scene a second time (1.7-2.7 s on Greyfell).
        self.refresh_water();
        // The lint runs on open: a map a modeller opens should say what is wrong with it
        // without a second click.
        self.run_lint();
        Ok(())
    }

    /// Whether a map is open.
    pub fn has_map(&self) -> bool {
        self.map.is_some()
    }

    /// Whether the map has unsaved height cells, tile cells or starting buildings. The shell's
    /// Play path asks this before it launches the game on the last save.
    #[allow(dead_code)]
    pub fn is_dirty(&self) -> bool {
        self.map.as_ref().is_some_and(OpenMap::is_dirty)
    }

    /// Take what the shell must do after this frame.
    pub fn take_wanted(&mut self) -> Wanted {
        std::mem::take(&mut self.want)
    }

    /// The passability grid of the map as it now stands, when one was computed. The shell draws
    /// it over the ground when the overlay is on.
    #[allow(dead_code)]
    pub fn passability_grid(&self) -> Option<&PassabilityGrid> {
        self.passability.as_ref()
    }

    /// Recompute the passability grid from the document and the unsaved tiles.
    pub fn refresh_passability(&mut self) {
        self.passability_texture = None;
        let analysed = match self.map.as_ref() {
            Some(map) => PassabilityGrid::analyse(map.document(), Some(map.tiles().tiles())),
            None => {
                self.passability = None;
                return;
            }
        };
        match analysed {
            Ok(grid) => {
                self.passability = Some(grid);
                self.passability_note = None;
            }
            Err(e) => {
                self.passability = None;
                self.passability_note = Some(e.to_string());
            }
        }
    }

    /// Run the map lint (it computes the passability grid first, so the two cannot disagree).
    pub fn run_lint(&mut self) {
        self.refresh_passability();
        let (Some(pass), Some(map)) = (self.passability.as_ref(), self.map.as_ref()) else {
            self.lint = None;
            self.lint_stale = false;
            return;
        };
        // The live water list, so a body placed and not yet saved is linted too.
        let mut placements = lint::Placements::from_document(map.document());
        placements.water = map.water().sources().iter().map(|s| (s.x, s.y)).collect();
        self.lint = Some(lint::lint_grid(pass, map.heights(), &placements));
        self.lint_stale = false;
        self.selected_issue = None;
    }

    /// Point the camera at a cell (a lint row's click).
    pub fn look_at(&mut self, x: u16, y: u16) {
        let raw = self.map.as_ref().and_then(|m| m.height(x, y)).unwrap_or(0);
        self.camera.look_at_cell(f32::from(x), f32::from(y), raw);
        self.camera
            .clamp_target(self.map.as_ref().map(OpenMap::side));
    }

    /// The default destination of a save, `<folder>/<map>_edited.map`. An edited map is game
    /// data, so it never lands in a source tree: the folder is the project's `maps/` when a
    /// project is saved (the project folder is its mod), else [`scratch_dir`].
    pub fn default_save_path(&self, project_dir: Option<&Path>) -> PathBuf {
        let dir = match project_dir {
            Some(project) => project.join("maps"),
            None => scratch_dir(),
        };
        let name = self
            .map
            .as_ref()
            .map(|m| format!("{}_edited.map", m.name()))
            .unwrap_or_else(|| "edited.map".to_string());
        dir.join(name)
    }

    /// Save the map to `path` (never the source) and remember it for Play.
    pub fn save(&mut self, path: &Path) -> Result<(), String> {
        let Some(map) = self.map.as_mut() else {
            return Err("no map is open".to_string());
        };
        let report = map.save_to(path).map_err(|e| e.to_string())?;
        self.saved_path = Some(report.path.clone());
        self.notice = Some(format!(
            "Saved {} ({} height cell{}, {} tile cell{}{}{}{}; {} byte{} differ from the \
             source, {} block{} re-encoded)",
            report.path.display(),
            report.height_cells,
            crate::ui::widgets::plural_suffix(report.height_cells),
            report.tile_cells,
            crate::ui::widgets::plural_suffix(report.tile_cells),
            if report.buildings {
                ", the starting buildings"
            } else {
                ""
            },
            if report.water {
                ", the water levels"
            } else {
                ""
            },
            if report.minimap { ", the minimap" } else { "" },
            report.differing_bytes,
            crate::ui::widgets::plural_suffix(report.differing_bytes),
            report.reencoded,
            crate::ui::widgets::plural_suffix(report.reencoded)
        ));
        Ok(())
    }

    /// Whether Ctrl+Z has something to undo: any of the three map histories took an edit.
    pub fn can_undo(&self) -> bool {
        !self.edits.is_empty()
    }

    /// Whether Ctrl+Y has something to redo.
    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// The history the map's last edit went to (the shell's journal key).
    pub fn last_edit(&self) -> Option<EditKind> {
        self.edits.last().copied()
    }

    /// Record that one of the map histories took an edit, so [`Self::undo`] walks the map's
    /// edits across tools in the order they were made, and hand the project-wide History its name.
    fn note_edit(&mut self, kind: EditKind, name: String) {
        self.steps.note(crate::ui::history::Owner::MapTerrain, name);
        self.edits.push(kind);
        self.undone.clear();
        // The Problems dock's map rows are live: a changed map is linted again shortly after
        // (the shell waits for the stroke to stop; `crate::app::LIVE_DELAY_MS`).
        self.lint_stale = true;
        // A history drops its oldest stroke past its cap ([`history::MAX_ENTRIES`]); the order
        // follows it, so the two can never disagree about what the oldest edit is.
        for kind in [EditKind::Heights, EditKind::Tiles, EditKind::Water] {
            let kept = match kind {
                EditKind::Heights => self.history.undo_len(),
                EditKind::Tiles => self.paint_history.undo_len(),
                EditKind::Water => self.water_history.undo_len(),
            };
            let mut excess = self.edits.iter().filter(|k| **k == kind).count() > kept;
            while excess {
                match self.edits.iter().position(|k| *k == kind) {
                    Some(at) => {
                        self.edits.remove(at);
                    }
                    None => break,
                }
                excess = self.edits.iter().filter(|k| **k == kind).count() > kept;
            }
        }
    }

    /// Undo the map's last edit, whichever history took it. Returns whether it undid something.
    pub fn undo(&mut self) -> bool {
        let Some(kind) = self.edits.pop() else {
            self.notice = Some("Nothing to undo".to_string());
            return false;
        };
        let done = match kind {
            EditKind::Heights => match self.history.take_undo() {
                Some(stroke) => {
                    self.replay(&stroke, true);
                    self.notice = Some(format!(
                        "Undid a height stroke of {} cell{}",
                        stroke.len(),
                        crate::ui::widgets::plural_suffix(stroke.len())
                    ));
                    true
                }
                None => false,
            },
            EditKind::Tiles => match self.paint_history.take_undo() {
                Some(stroke) => {
                    if let Some(map) = self.map.as_mut() {
                        map.replay_tiles(&stroke, true);
                    }
                    self.after_tile_change();
                    self.notice = Some(format!(
                        "Undid a tile stroke of {} cell{}",
                        stroke.len(),
                        crate::ui::widgets::plural_suffix(stroke.len())
                    ));
                    true
                }
                None => false,
            },
            EditKind::Water => match self.water_history.take_undo() {
                Some(edit) => {
                    match edit {
                        WaterEdit::Depth { index, before, .. } => {
                            if let Some(map) = self.map.as_mut() {
                                let _ = map.set_water_depth(index, before);
                            }
                            self.notice =
                                Some(format!("Undid water body {index}: depth {before} again"));
                        }
                        WaterEdit::Add { index, .. } => {
                            if let Some(map) = self.map.as_mut() {
                                let _ = map.remove_water_body(index);
                            }
                            self.notice = Some(format!("Undid the placed water body {index}"));
                        }
                        WaterEdit::Remove { index, source } => {
                            if let Some(map) = self.map.as_mut() {
                                let _ = map.insert_water_body(index, source);
                            }
                            self.notice = Some(format!("Undid the removal of water body {index}"));
                        }
                    }
                    self.water_stale = true;
                    self.refresh_water_if_stale();
                    self.want.water_mesh = true;
                    self.edited_frame = true;
                    self.lint_stale = true;
                    true
                }
                None => false,
            },
        };
        if done {
            self.undone.push(kind);
        } else {
            self.edits.push(kind);
            self.notice = Some(format!("Nothing to undo in the {} history", kind.label()));
        }
        done
    }
    /// Redo the map's last undone edit, whichever history took it. Returns whether it redid
    /// something.
    pub fn redo(&mut self) -> bool {
        let Some(kind) = self.undone.pop() else {
            self.notice = Some("Nothing to redo".to_string());
            return false;
        };
        let done = match kind {
            EditKind::Heights => match self.history.take_redo() {
                Some(stroke) => {
                    self.replay(&stroke, false);
                    self.notice = Some(format!(
                        "Redid a height stroke of {} cell{}",
                        stroke.len(),
                        crate::ui::widgets::plural_suffix(stroke.len())
                    ));
                    true
                }
                None => false,
            },
            EditKind::Tiles => match self.paint_history.take_redo() {
                Some(stroke) => {
                    if let Some(map) = self.map.as_mut() {
                        map.replay_tiles(&stroke, false);
                    }
                    self.after_tile_change();
                    self.notice = Some(format!(
                        "Redid a tile stroke of {} cell{}",
                        stroke.len(),
                        crate::ui::widgets::plural_suffix(stroke.len())
                    ));
                    true
                }
                None => false,
            },
            EditKind::Water => match self.water_history.take_redo() {
                Some(edit) => {
                    match edit {
                        WaterEdit::Depth { index, after, .. } => {
                            if let Some(map) = self.map.as_mut() {
                                let _ = map.set_water_depth(index, after);
                            }
                            self.notice = Some(format!("Redid water body {index}: depth {after}"));
                        }
                        WaterEdit::Add { index, source } => {
                            if let Some(map) = self.map.as_mut() {
                                let _ = map.insert_water_body(index, source);
                            }
                            self.notice = Some(format!("Redid the placed water body {index}"));
                        }
                        WaterEdit::Remove { index, .. } => {
                            if let Some(map) = self.map.as_mut() {
                                let _ = map.remove_water_body(index);
                            }
                            self.notice = Some(format!("Redid the removal of water body {index}"));
                        }
                    }
                    self.water_stale = true;
                    self.refresh_water_if_stale();
                    self.want.water_mesh = true;
                    self.edited_frame = true;
                    self.lint_stale = true;
                    true
                }
                None => false,
            },
        };
        if done {
            self.edits.push(kind);
        } else {
            self.undone.push(kind);
            self.notice = Some(format!("Nothing to redo in the {} history", kind.label()));
        }
        done
    }

    /// Apply a height stroke's changes to the height field, backwards (`undo`) or forwards.
    fn replay(&mut self, stroke: &[CellChange], undo: bool) {
        let Some(map) = self.map.as_mut() else {
            return;
        };
        let mut cells = Vec::with_capacity(stroke.len());
        for c in stroke {
            let value = if undo { c.before } else { c.after };
            if map.set_height(c.x, c.y, value).is_some() {
                cells.push((c.x, c.y));
            }
        }
        self.water_stale = true;
        self.want.water_mesh = true;
        self.edited_frame = true;
        self.want.ground_cells.extend(cells);
        // A height stroke moves water levels with it: the Problems dock's map rows follow.
        self.lint_stale = true;
    }

    /// What a tile change asks for: the scene (its ground and tile colours) is rebuilt and, when
    /// the passability overlay is on, the grid and its minimap follow.
    fn after_tile_change(&mut self) {
        self.want.rebuild_scene = true;
        self.lint_stale = true;
        if self.overlay == OverlayMode::Passability {
            self.refresh_passability();
        }
    }

    /// Rebuild the water bodies from the map's sources and height field: each body's level, its
    /// flooded cells and how many of them are deep (blocked) water.
    pub fn refresh_water(&mut self) {
        self.water_stale = false;
        self.water_bodies.clear();
        self.water_flood.clear();
        let Some(map) = self.map.as_ref() else {
            return;
        };
        let side = map.side();
        let heights = map.heights();
        let flooded = water::flood(map.water(), side, heights);
        let anchors = Anchors::from_map(map);
        for (index, source) in map.water().sources().iter().enumerate() {
            let body = flooded.get(index).cloned().flatten();
            let (covered_fixed, covered_loose) = body
                .as_ref()
                .map_or((0, 0), |b| protect::covered(b, &anchors));
            self.water_bodies.push(WaterBodyInfo {
                covered_fixed,
                covered_loose,
                seed: (source.x, source.y),
                depth: source.depth,
                level: body.as_ref().map_or(0, |b| b.level),
                cells: body.as_ref().map_or(0, |b| b.cells.len()),
                deep: body
                    .as_ref()
                    .map_or(0, |b| water::deep_cells(b, heights, side)),
            });
        }
        self.water_flood = flooded;
        if self
            .selected_water
            .is_some_and(|i| i >= self.water_bodies.len())
        {
            self.selected_water = None;
        }
    }

    /// Rebuild the body list when a height or a depth changed it.
    pub(crate) fn refresh_water_if_stale(&mut self) {
        if self.water_stale {
            self.refresh_water();
        }
    }

    /// Set one water body's depth (its level is its seed's ground plus the depth), undoable and
    /// saved with the map.
    pub fn set_water_depth(&mut self, index: usize, depth: u16) {
        // The rule (`protect`): a level that would flood a building, portal or start point is
        // refused, naming the first cell.
        if let Some(map) = self.map.as_ref() {
            let blockers = protect::depth_blockers(
                map.water(),
                index,
                depth,
                map.side(),
                map.heights(),
                &Anchors::from_map(map),
            );
            if let Some((x, y)) = blockers.first().copied() {
                let side = map.side();
                self.mark_refused(
                    &super::refusal_overlay::marks_around(&blockers, side),
                    false,
                );
                self.notice = Some(format!(
                    "Not changed: that level would flood {} building{} or start point{}, the \
                     first at ({x}, {y}). Lower the level or move them first.",
                    blockers.len(),
                    crate::ui::widgets::plural_suffix(blockers.len()),
                    crate::ui::widgets::plural_suffix(blockers.len())
                ));
                return;
            }
        }
        let Some(map) = self.map.as_mut() else {
            return;
        };
        match map.set_water_depth(index, depth) {
            Ok(before) => {
                self.water_history.push(WaterEdit::Depth {
                    index,
                    before,
                    after: depth,
                });
                self.note_edit(
                    EditKind::Water,
                    format!("water body {index}: depth {before} -> {depth}"),
                );
                self.edited_frame = true;
                self.water_stale = true;
                self.want.water_mesh = true;
                self.notice = Some(format!(
                    "Water body {index}: depth {before} -> {depth} (the viewport floods the new \
                     level)"
                ));
            }
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    /// Place a new water body at a cell: the seed plus the panel's depth, in the same save as the
    /// other map edits. Undo takes it out again ([`WaterEdit::Add`]). A refused placement (outside
    /// the map, the count byte's reach, a spot the game would drop the body from) is reported,
    /// never a panic.
    pub fn try_place_water_body(
        &mut self,
        x: u16,
        y: u16,
        depth: u16,
        kind: u8,
    ) -> Result<usize, String> {
        let Some(side) = self.map.as_ref().map(|m| m.side()) else {
            return Err("no map is open".to_string());
        };
        // The engine's own seed guard (MAP-01-10, 0x00752650): the game drops a body whose seed
        // stands in the border band, in the void or on an object, so the tool refuses it here and
        // says why instead of writing a body the map loses on load.
        if let Some(problem) = self.water_seed_problem(side, x, y) {
            if problem == water::SeedProblem::OnObject {
                self.mark_refused(
                    &super::refusal_overlay::marks_around(&[(x, y)], side),
                    false,
                );
            }
            return Err(problem.message().to_string());
        }
        let Some(map) = self.map.as_mut() else {
            return Err("no map is open".to_string());
        };
        let index = map
            .add_water_body(x, y, depth, kind)
            .map_err(|e| e.to_string())?;
        let source = map
            .water()
            .source(index)
            .unwrap_or(water::WaterSource { x, y, depth, kind });
        self.water_history.push(WaterEdit::Add { index, source });
        self.note_edit(
            EditKind::Water,
            format!("placed water body {index} at ({x}, {y})"),
        );
        self.edited_frame = true;
        self.water_stale = true;
        self.want.water_mesh = true;
        self.refresh_water();
        self.selected_water = Some(index);
        self.notice = Some(format!(
            "Placed water body {index} at ({x}, {y}): its level is the seed's ground plus {depth}"
        ));
        Ok(index)
    }

    /// [`Self::try_place_water_body`] with the refusal in the notice line (the panel's click).
    pub fn place_water_body(&mut self, x: u16, y: u16, depth: u16, kind: u8) {
        if let Err(e) = self.try_place_water_body(x, y, depth, kind) {
            self.notice = Some(e);
        }
    }

    /// Why the game would drop a water body seeded at a cell, if it would (MAP-01-10): the
    /// engine's seed guard over what the editor knows — the live tile layer for the void, the
    /// editor's own flood for a cell an existing body already covers, and the map's object,
    /// building and portal anchors for an object standing there.
    fn water_seed_problem(&mut self, side: u16, x: u16, y: u16) -> Option<water::SeedProblem> {
        // The cached flood (refreshed only when a height or a body changed), not a new flood of
        // the whole map per click.
        self.refresh_water_if_stale();
        let map = self.map.as_ref()?;
        let void = map.tiles().get(x, y) == Some(0);
        let covered = self
            .water_flood
            .iter()
            .flatten()
            .any(|body| body.cells.contains(&(x, y)));
        let object = Anchors::from_map(map).any_on((x, y));
        water::seed_problem(side, x, y, void, covered, object)
    }

    /// Move one body's **level** by `delta` height units (the depth follows the seed's ground).
    pub fn adjust_water_level(&mut self, index: usize, delta: i32) {
        let (depth, level) = {
            let Some(map) = self.map.as_ref() else {
                return;
            };
            let Some(source) = map.water().source(index) else {
                self.notice = Some(water::WaterError::NoSuchSource(index).to_string());
                return;
            };
            let Some(level) = water::level_of(&source, map.heights(), map.side()) else {
                return;
            };
            let target = (i64::from(level) + i64::from(delta)).clamp(0, 100_000) as u32;
            let Some(depth) =
                water::depth_for_level(target, map.heights(), map.side(), source.x, source.y)
            else {
                return;
            };
            (depth, level)
        };
        let _ = level;
        self.set_water_depth(index, depth);
    }

    /// One click of the water tool (r70: one gesture, no "arm a placement" step): a click on
    /// water selects that body, a click on dry ground adds a body there with the panel's depth
    /// above the clicked ground. (`pending_water`, set by a scripted run, still forces a
    /// placement.)
    pub fn water_click(&mut self, x: u16, y: u16) {
        if let Some((depth, kind)) = self.pending_water.take() {
            self.place_water_body(x, y, depth, kind);
            return;
        }
        self.refresh_water_if_stale();
        if self.water_body_at(x, y).is_some() {
            self.select_water_near(x, y);
        } else {
            self.place_water_body(x, y, self.new_water_depth, self.new_water_kind);
        }
    }

    /// Mark cells in red on the map for a few seconds: what an edit just refused. `append` adds to
    /// the marks of the same stroke; otherwise they replace the old ones.
    pub fn mark_refused(&mut self, cells: &[(u16, u16)], append: bool) {
        if !append {
            self.refused_marks.clear();
        }
        for cell in cells {
            if self.refused_marks.len() < super::refusal_overlay::MAX_MARKS
                && !self.refused_marks.contains(cell)
            {
                self.refused_marks.push(*cell);
            }
        }
        self.refused_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(8));
        self.refused_version = self.refused_version.wrapping_add(1);
    }

    /// The cells to draw in red now, and the version of that list. A list that ran out is
    /// cleared (and the version moves, so the shell erases the marks).
    pub fn refusal_marks(&mut self) -> (&[(u16, u16)], u64) {
        if self
            .refused_until
            .is_some_and(|until| std::time::Instant::now() >= until)
        {
            self.refused_until = None;
            self.refused_marks.clear();
            self.refused_version = self.refused_version.wrapping_add(1);
        }
        (&self.refused_marks, self.refused_version)
    }

    /// The index of the body whose water covers the cell.
    pub fn water_body_at(&self, x: u16, y: u16) -> Option<usize> {
        self.water_flood
            .iter()
            .position(|body| body.as_ref().is_some_and(|b| b.cells.contains(&(x, y))))
    }

    /// Delete the selected water body (undoable): the sea level of the map is unaffected.
    pub fn remove_water_body(&mut self, index: usize) {
        let Some(map) = self.map.as_mut() else {
            return;
        };
        match map.remove_water_body(index) {
            Ok(source) => {
                self.water_history.push(WaterEdit::Remove { index, source });
                self.note_edit(EditKind::Water, format!("removed water body {index}"));
                self.edited_frame = true;
                self.water_stale = true;
                self.want.water_mesh = true;
                self.selected_water = None;
                self.notice = Some(format!(
                    "Removed water body {index} (Ctrl+Z brings it back)"
                ));
                self.refresh_water();
            }
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    /// Select the water body at a cell (the panel's row or a viewport click).
    pub fn select_water(&mut self, index: usize) {
        self.refresh_water_if_stale();
        match self.water_bodies.get(index) {
            Some(body) => {
                self.selected_water = Some(index);
                self.notice = Some(format!(
                    "Water body {index} at ({}, {}): level {}{}",
                    body.seed.0,
                    body.seed.1,
                    body.level,
                    if body.deep > 0 {
                        format!(
                            ", {} deep cell{} blocked",
                            body.deep,
                            crate::ui::widgets::plural_suffix(body.deep)
                        )
                    } else {
                        String::new()
                    }
                ));
            }
            None => self.notice = Some(water::WaterError::NoSuchSource(index).to_string()),
        }
    }

    /// Select the body a viewport click lands on: the body whose water covers the cell, else the
    /// one whose seed is nearest.
    pub fn select_water_near(&mut self, x: u16, y: u16) {
        self.refresh_water_if_stale();
        if self.water_bodies.is_empty() {
            self.notice = Some("The map has no water body".to_string());
            return;
        }
        let hit = self.water_body_at(x, y);
        let index = hit.or_else(|| {
            self.water_bodies
                .iter()
                .enumerate()
                .min_by_key(|(_, b)| {
                    (i32::from(b.seed.0) - i32::from(x)).abs()
                        + (i32::from(b.seed.1) - i32::from(y)).abs()
                })
                .map(|(i, _)| i)
        });
        if let Some(index) = index {
            self.select_water(index);
        }
    }

    /// Point the camera at a cell from `distance` world units away (the scripted camera step and
    /// the panel's close-ups).
    pub fn set_camera(&mut self, x: f32, y: f32, distance: f32) {
        if !x.is_finite() || !y.is_finite() || !distance.is_finite() {
            return;
        }
        let raw = self
            .map
            .as_ref()
            .and_then(|m| {
                let (cx, cy) = (x.max(0.0) as u16, y.max(0.0) as u16);
                m.height(cx, cy)
            })
            .unwrap_or(0);
        self.camera.look_at_cell(x, y, raw);
        self.camera.distance = distance.clamp(
            crate::terrain::camera::MIN_DISTANCE,
            crate::terrain::camera::MAX_DISTANCE,
        );
        self.camera
            .clamp_target(self.map.as_ref().map(OpenMap::side));
    }

    /// One tool step at a cell: the viewport's drag step and a scripted run's `brush:`/`paint:`
    /// step. The active tool decides what it does.
    pub fn brush_step(&mut self, x: u16, y: u16, dt: f32) {
        match self.tool {
            Tool::Height => self.height_step(x, y, dt),
            Tool::Paint => self.paint_step(x, y),
            Tool::Water => self.water_click(x, y),
            Tool::Measure => {}
        }
    }

    /// Show the **tile view** (each cell's tile type as a flat colour) or the textured one. The
    /// right bar offers this as one checkbox (owner, 2026-11-09): the tile view is a way of
    /// looking at the same map, not a second mode. Choosing it brings the paint tool, so the
    /// tile-id picker is where the author looks.
    pub fn set_show_tiles(&mut self, show: bool) {
        let mode = if show {
            ViewMode::Tiles
        } else {
            ViewMode::Textured
        };
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        if show {
            self.tool = Tool::Paint;
        }
        self.want.rebuild_scene = true;
    }

    /// Whether the tile view is on.
    pub fn show_tiles(&self) -> bool {
        self.mode == ViewMode::Tiles
    }

    /// Choose the overlay drawn over the ground: the floating overlay toggles, the inspector's
    /// picker and a scripted `overlay=` step all come through here, so the passability grid is
    /// recomputed exactly when it is shown and the scene rebuild is asked for once.
    pub fn set_overlay(&mut self, mode: OverlayMode) {
        if self.overlay == mode {
            return;
        }
        self.overlay = mode;
        if mode == OverlayMode::Passability {
            self.refresh_passability();
        }
        self.want.rebuild_scene = true;
    }

    /// The height brush's footprint under the pointer, which the scene draws on the ground
    /// ([`super::brush_overlay`]): the cell and the brush's radius. `None` when the height brush
    /// is not the active tool, or when no cell is under the pointer.
    ///
    /// The shell's per-frame call is the lead's line ([`super::brush_overlay::sync`] takes this
    /// answer); the tests are the caller until then.
    #[allow(dead_code)]
    pub fn brush_preview(&self) -> Option<((u16, u16), f32)> {
        let radius = match self.tool {
            Tool::Height => self.brush.radius,
            Tool::Paint => self.paint.radius,
            Tool::Water | Tool::Measure => return None,
        };
        let cell = self.hover.or(self.scripted_hover)?;
        Some((cell, radius))
    }

    /// Carry out one step of the terrain vocabulary a scripted run drives (the shell parses a
    /// `terrain:<step>` verb and calls this, so the window proof can reach every tool):
    ///
    /// * `tool=height|paint|water|measure` — the active tool. (`tool=start` is gone: a starting
    ///   building is a placement, see the `place:` steps of [`crate::place::script_step`]; the
    ///   Start points tool of the tool strip places a start point the same way.)
    /// * `view=textured|tiles` — the view mode;
    /// * `overlay=none|passability` — the overlay (`passability` recomputes the grid);
    /// * `water=select:N|depth:D|raise:N|lower:N|add:X,Y,DEPTH` — a body's selection, its depth,
    ///   or a placed body (the level is the seed's ground plus the depth);
    /// * `ground=NAME|ROW` — the paint brush's ground, by its label or its material row;
    /// * `tile=N` — the paint brush's tile id;
    /// * `paintsize=R` — the paint brush's radius in cells;
    /// * `paint=X,Y` — one step of the paint brush;
    /// * `measure=X,Y` — one end of the measure line (the first click marks the start, the next the
    ///   end; `measure=none` clears it);
    /// * `hover=X,Y` — the cell the brush's ground footprint is drawn at (`hover=none` clears it;
    ///   a capture has no pointer, and a real hover wins over this);
    /// * `lint` — run the lint.
    ///
    /// A step that names an unknown tool, mode or number is an error (the shell shows it in the
    /// status bar), never a panic.
    pub fn apply_step(&mut self, step: &str) -> Result<(), String> {
        let (verb, value) = step.split_once('=').unwrap_or((step, ""));
        let (verb, value) = (verb.trim(), value.trim());
        match verb {
            "tool" => {
                self.tool = match value.to_ascii_lowercase().as_str() {
                    "height" => Tool::Height,
                    "paint" => Tool::Paint,
                    "water" => {
                        self.refresh_water();
                        Tool::Water
                    }
                    "measure" => Tool::Measure,
                    other => return Err(format!("no terrain tool '{other}'")),
                };
                // A scripted tool step picks the tool for real: the map opens on Select, so a
                // step that only set `tool` would leave the pointer with the placement input.
                self.tool_released = false;
                Ok(())
            }
            "view" => {
                match value.to_ascii_lowercase().as_str() {
                    "textured" => self.set_show_tiles(false),
                    "tiles" => self.set_show_tiles(true),
                    other => return Err(format!("no view mode '{other}'")),
                }
                Ok(())
            }
            "overlay" => {
                self.set_overlay(match value.to_ascii_lowercase().as_str() {
                    "none" => OverlayMode::None,
                    "passability" => OverlayMode::Passability,
                    other => return Err(format!("no overlay '{other}'")),
                });
                Ok(())
            }
            "ground" => {
                let wanted = value.to_ascii_lowercase();
                let found: Option<(u8, String)> = match self.tile_names.as_ref() {
                    Some(names) => {
                        let row = wanted.parse::<u8>().ok();
                        let pick = names.pickable().iter().copied().find(|p| {
                            row.is_some_and(|row| p.row() == row)
                                || names.ground_label(p.row()).eq_ignore_ascii_case(&wanted)
                                || names
                                    .ground_label(p.row())
                                    .to_ascii_lowercase()
                                    .starts_with(&wanted)
                        });
                        pick.map(|p| (p.tile, names.ground_label(p.row())))
                    }
                    None => None,
                };
                let Some((tile, label)) = found else {
                    return Err(format!("no paintable ground '{value}' in this map's table"));
                };
                self.paint.tile = tile;
                self.tool = Tool::Paint;
                self.notice = Some(format!("Painting with {label} (tile {tile})"));
                Ok(())
            }
            "tile" => {
                let tile: u8 = value
                    .parse()
                    .map_err(|_| format!("tile needs an id 0..=254: '{value}'"))?;
                self.paint.tile = tile;
                Ok(())
            }
            "paintsize" => {
                let radius: f32 = value
                    .parse()
                    .map_err(|_| format!("paintsize needs a radius in cells: '{value}'"))?;
                self.paint.radius = radius.clamp(brush::BRUSH_MIN_RADIUS, brush::BRUSH_MAX_RADIUS);
                Ok(())
            }
            "paint" => {
                let (x, y) = parse_cell(value)?;
                self.paint_step(x, y);
                Ok(())
            }
            "place" | "move" | "select" => Err(
                "starting buildings are placed from the Buildings palette now (place:pick:buildings:ID, \
                 then place:at:X,Y; place:select:X,Y selects a record)"
                    .to_string(),
            ),
            "measure" => {
                // `measure=X,Y` marks one end, `measure=none` clears the line (UX-15).
                if value.eq_ignore_ascii_case("none") || value.is_empty() {
                    self.measure = None;
                    return Ok(());
                }
                let cell = parse_cell(value)?;
                self.measure_click(cell);
                Ok(())
            }
            "lintmarks" => {
                // `lintmarks=on|off`: the amber marks at the lint's cells over the view (UX-15).
                self.show_lint = !matches!(value.to_ascii_lowercase().as_str(), "0" | "off" | "false");
                if self.show_lint && self.lint.is_none() {
                    self.run_lint();
                }
                Ok(())
            }
            "lint" => {
                self.run_lint();
                Ok(())
            }
            "hover" => {
                if value.eq_ignore_ascii_case("none") || value.is_empty() {
                    self.scripted_hover = None;
                } else {
                    self.scripted_hover = Some(parse_cell(value)?);
                    // The footprint belongs to the height brush.
                    self.tool = Tool::Height;
                }
                Ok(())
            }
            "water" => {
                let (verb, arg) = value.split_once(':').unwrap_or((value, ""));
                let number = |text: &str| -> Result<i64, String> {
                    text.trim()
                        .parse::<i64>()
                        .map_err(|_| format!("water {verb} needs a number: '{text}'"))
                };
                match verb.trim() {
                    "add" => {
                        // `water=add:X,Y,DEPTH`: a new body at a seed, its level the seed's
                        // ground plus the depth.
                        let parts: Vec<&str> = arg.split(',').map(str::trim).collect();
                        let (Some(x), Some(y), Some(depth)) =
                            (parts.first(), parts.get(1), parts.get(2))
                        else {
                            return Err(format!("water=add needs X,Y,DEPTH: '{arg}'"));
                        };
                        let (x, y) = parse_cell(&format!("{x},{y}"))?;
                        let depth: u16 = depth
                            .parse()
                            .map_err(|_| format!("water=add: bad depth '{depth}'"))?;
                        self.try_place_water_body(x, y, depth, self.new_water_kind)
                            .map_err(|e| format!("water=add: {e}"))?;
                        Ok(())
                    }
                    "select" => {
                        let index = usize::try_from(number(arg)?)
                            .map_err(|_| format!("water select: '{arg}'"))?;
                        self.select_water(index);
                        Ok(())
                    }
                    "depth" | "raise" | "lower" => {
                        let Some(index) = self.selected_water else {
                            return Err("water: no body is selected (water=select:N first)".into());
                        };
                        match verb.trim() {
                            "depth" => {
                                let depth = u16::try_from(number(arg)?)
                                    .map_err(|_| format!("water depth: '{arg}'"))?;
                                self.set_water_depth(index, depth);
                            }
                            _ => {
                                let amount = if arg.trim().is_empty() {
                                    10
                                } else {
                                    number(arg)?
                                };
                                let delta = i32::try_from(amount)
                                    .map_err(|_| format!("water {verb}: '{arg}'"))?;
                                let delta = if verb.trim() == "lower" {
                                    -delta
                                } else {
                                    delta
                                };
                                self.adjust_water_level(index, delta);
                            }
                        }
                        Ok(())
                    }
                    other => Err(format!("no water step 'water={other}:'")),
                }
            }
            "climate" => {
                if value.eq_ignore_ascii_case("map") || value.eq_ignore_ascii_case("own") {
                    return self.set_climate_type(climate::ClimateChoice::Map);
                }
                let byte = climate::TYPES
                    .iter()
                    .find(|(n, name)| {
                        *n == value.parse::<u8>().unwrap_or(u8::MAX)
                            || name.eq_ignore_ascii_case(value)
                    })
                    .map(|(n, _)| *n)
                    .ok_or_else(|| {
                        format!(
                            "climate needs 'map', a type 0..=7 or a name (Clear, Cloudy, …): \
                             '{value}'"
                        )
                    })?;
                self.set_climate_type(climate::ClimateChoice::Type(byte))
            }
            "minimap" => {
                if let Some(rule) = minimap::MinimapRule::from_name(value).or({
                    if value.trim().is_empty() {
                        Some(self.minimap_rule)
                    } else {
                        None
                    }
                }) {
                    self.minimap_rule = rule;
                } else if !value.trim().is_empty() {
                    return Err(format!(
                        "minimap needs no value or one of shaded|blocks|textures|palette: '{value}'"
                    ));
                }
                self.regenerate_minimap();
                Ok(())
            }
            "camera" => {
                let (x, y, distance) = parse_camera(value)?;
                self.set_camera(x, y, distance);
                Ok(())
            }
            "pitch" => {
                // The camera's pitch in degrees below the horizon (`terrain:pitch=80` looks nearly
                // straight down), for a capture of a flat footprint.
                let degrees: f32 = value
                    .trim()
                    .parse()
                    .map_err(|_| format!("pitch needs degrees: '{value}'"))?;
                self.camera.pitch = (-degrees.to_radians()).clamp(
                    crate::terrain::camera::MIN_PITCH,
                    crate::terrain::camera::MAX_PITCH,
                );
                Ok(())
            }
            other => Err(format!("no terrain step '{other}'")),
        }
    }

    /// The panel's climate picker: draw the map's own weather type or a shipped type (chunk
    /// `0x1F40`; RENDER-03-14), and rebuild the viewport's sky, fog and light from that type's
    /// tables.
    pub fn set_climate_type(&mut self, choice: climate::ClimateChoice) -> Result<(), String> {
        let Some(map) = self.map.as_mut() else {
            return Err("no map is open".to_string());
        };
        let storable = map.preview_climate(choice);
        self.climate = choice;
        self.want.rebuild_scene = true;
        self.edited_frame |= storable;
        self.notice = Some(match choice {
            climate::ClimateChoice::Map => "Climate: the map's own weather type".to_string(),
            climate::ClimateChoice::Type(byte) => format!(
                "Climate: type {byte} {} — the viewport draws its shipped sky, fog and light; {}",
                climate::type_name(byte),
                if storable {
                    "the save writes the byte"
                } else {
                    "this map carries no weather byte, so the pick is a preview only"
                }
            ),
        });
        Ok(())
    }

    /// Regenerate the minimap overview from the tiles and the map's own ground colours, keep it
    /// for the next save and show it in the panel beside the stored one.
    ///
    /// The colours come from the landscape textures' average pixels when the install's art is
    /// open (the game's own chunk-less rule) and from the tile palette otherwise; the panel names
    /// the rule it used.
    pub fn regenerate_minimap(&mut self) {
        self.minimap_preview = None;
        self.minimap_stored = None;
        let art = self.art.clone();
        let rule = self.minimap_rule;
        let Some(map) = self.map.as_mut() else {
            self.notice = Some("no map is open".to_string());
            return;
        };
        let Some(colours) = rule.colours(map.document(), art.as_deref()) else {
            self.notice = Some(format!(
                "Minimap: the {} rule needs the install's art, which is not open",
                rule.label()
            ));
            return;
        };
        let colours = if colours.is_empty() {
            // The chosen rule resolved nothing (a ground row without a colour, an image that did
            // not decode): the palette still names every tile.
            minimap::tile_colours_palette(map.document())
        } else {
            colours
        };
        if colours.is_empty() {
            self.notice = Some(
                "Minimap: the map's tile table names no ground, so no raster was built".to_string(),
            );
            return;
        }
        let source = colours.source;
        if !map.regenerate_minimap(&colours) {
            self.notice = Some("The map could not take a minimap overview".to_string());
            return;
        }
        self.edited_frame = true;
        self.minimap_stamp = self.minimap_stamp.wrapping_add(1);
        self.minimap_key = None;
        let difference = map
            .generated_minimap()
            .and_then(|raster| minimap_difference(map.stored_minimap().as_deref(), &raster));
        self.notice = Some(match difference {
            Some((mean, void_stored, void_ours)) => format!(
                "Minimap regenerated from {source}: mean |Δ| {mean:.1} per channel against the \
                 stored raster, void texels stored {:.1} %, ours {:.1} % (Save writes it; nothing \
                 is written before the button)",
                void_stored * 100.0,
                void_ours * 100.0
            ),
            None => format!(
                "Minimap regenerated from {source} (Save writes it; nothing is written before the \
                 button)"
            ),
        });
    }

    /// One height-brush step at a cell.
    pub fn height_step(&mut self, x: u16, y: u16, dt: f32) {
        let Some(map) = self.map.as_mut() else {
            return;
        };
        if self.stroke_start.is_none() {
            self.stroke_start = Some((x, y));
            self.flatten_to = map.height(x, y).unwrap_or(0);
        }
        let side = map.side();
        let mut changes = {
            let mut heights = Heights {
                side,
                values: map.height_field_mut(),
            };
            brush::apply(
                &mut heights,
                self.brush,
                (f32::from(x), f32::from(y)),
                dt,
                self.flatten_to,
            )
        };
        // The brush wrote the field itself, so `set_height` would see no change.
        for c in &changes {
            map.mark_height_changed(c.x, c.y);
        }
        self.edited_frame = true;
        self.water_stale = true;
        self.want
            .ground_cells
            .extend(changes.iter().map(|c| (c.x, c.y)));
        self.stroke.append(&mut changes);
    }

    /// One tile-paint step at a cell.
    pub fn paint_step(&mut self, x: u16, y: u16) {
        let Some(table) = self.tile_table.clone() else {
            self.notice = Some("the map carries no tile table".to_string());
            return;
        };
        if self.stroke_anchors.is_none() {
            self.stroke_anchors = self.map.as_ref().map(Anchors::from_map);
        }
        let result = match self.map.as_mut() {
            Some(map) => map.paint_tiles(&self.paint, &table, (f32::from(x), f32::from(y))),
            None => return,
        };
        match result {
            Ok(changes) if !changes.is_empty() => {
                // The rule (`protect`): the ground under a placed thing is never erased.
                let split = protect::split_void_paint(
                    changes,
                    self.stroke_anchors.as_ref().unwrap_or(&Anchors::default()),
                );
                if !split.refused.is_empty() {
                    self.paint_refused += split.refused.len();
                    let cells: Vec<(u16, u16)> = split.refused.iter().map(|c| (c.x, c.y)).collect();
                    let side = self.map.as_ref().map_or(0, OpenMap::side);
                    self.mark_refused(&super::refusal_overlay::marks_around(&cells, side), true);
                    if let Some(map) = self.map.as_mut() {
                        map.replay_tiles(&split.refused, true);
                    }
                }
                if split.kept.is_empty() {
                    return;
                }
                self.edited_frame = true;
                self.paint_steps.push(split.kept);
            }
            Ok(_) => {}
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    /// End the current stroke: push it to the history.
    pub fn end_stroke(&mut self) {
        match self.tool {
            Tool::Height => {
                if self.stroke.is_empty() {
                    self.stroke_start = None;
                    return;
                }
                let stroke = std::mem::take(&mut self.stroke);
                let cells = stroke.len();
                self.notice = Some(format!(
                    "{}: {cells} cell{} changed",
                    self.brush.kind.label(),
                    crate::ui::widgets::plural_suffix(cells)
                ));
                self.history.push(stroke);
                self.want.water_mesh = true;
                self.note_edit(
                    EditKind::Heights,
                    format!(
                        "{}: {cells} cell{}",
                        self.brush.kind.label(),
                        crate::ui::widgets::plural_suffix(cells)
                    ),
                );
                self.edited_frame = true;
                self.stroke_start = None;
            }
            Tool::Paint => {
                let steps = std::mem::take(&mut self.paint_steps);
                self.stroke_start = None;
                self.stroke_anchors = None;
                let refused = std::mem::take(&mut self.paint_refused);
                if steps.is_empty() {
                    if refused > 0 {
                        self.notice = Some(format!(
                            "Not painted: {refused} cell{} under placed things keep their ground",
                            crate::ui::widgets::plural_suffix(refused)
                        ));
                    }
                    return;
                }
                let stroke = paint::merge_stroke(&steps);
                if stroke.is_empty() {
                    return;
                }
                let kept = if refused > 0 {
                    format!(
                        ", {refused} cell{} under placed things kept their ground",
                        crate::ui::widgets::plural_suffix(refused)
                    )
                } else {
                    String::new()
                };
                let cells = stroke.len();
                self.notice = Some(format!(
                    "Paint: {cells} tile cell{} changed{kept}",
                    crate::ui::widgets::plural_suffix(cells)
                ));
                self.paint_history.push(stroke);
                self.note_edit(
                    EditKind::Tiles,
                    format!(
                        "paint: {cells} tile cell{}",
                        crate::ui::widgets::plural_suffix(cells)
                    ),
                );
                self.edited_frame = true;
                self.after_tile_change();
            }
            Tool::Water => {
                self.stroke_start = None;
            }
            Tool::Measure => {
                // Measuring changes nothing: there is no stroke to end.
                self.stroke_start = None;
            }
        }
    }

    /// The measure tool's click (UX-15): the first click marks the start, every later one the end.
    /// It changes nothing on the map; the viewport draws the two ends and their distance.
    pub fn measure_click(&mut self, cell: (u16, u16)) {
        match self.measure.as_mut() {
            Some((_from, to)) => {
                *to = cell;
            }
            None => self.measure = Some((cell, cell)),
        }
    }

    /// How many 8-way steps apart two cells are: the engine's walk grid takes each of the eight
    /// neighbours in one step (MAP-01-08), so the step count is the larger coordinate difference.
    pub fn measure_steps(from: (u16, u16), to: (u16, u16)) -> u32 {
        let dx = u32::from(from.0.abs_diff(to.0));
        let dy = u32::from(from.1.abs_diff(to.1));
        dx.max(dy)
    }

    /// The measure line for the status line: the two cells and their distance, or `None` while
    /// no first click was made.
    pub fn measure_line(&self) -> Option<String> {
        let (from, to) = self.measure?;
        let steps = Self::measure_steps(from, to);
        let dx = i32::from(to.0) - i32::from(from.0);
        let dy = i32::from(to.1) - i32::from(from.1);
        Some(format!(
            "{} cells apart: ({}, {}) to ({}, {}) · Δ {} east, {} north",
            steps, from.0, from.1, to.0, to.1, dx, dy
        ))
    }

    /// The cell a viewport point picks: the camera's own ray against the height field (the
    /// engine's ray march, `sf_render::std_camera::ray_vs_heightfield`).
    pub fn pick(&self, pos: egui::Pos2, rect: Rect) -> Option<(u16, u16)> {
        let map = self.map.as_ref()?;
        let (w, h) = (rect.width().max(1.0), rect.height().max(1.0));
        let (px, py) = (pos.x - rect.min.x, pos.y - rect.min.y);
        let (eye, dir) = self.camera.ray(px, py, w as u32, h as u32);
        let grid = HeightGrid::new(map.side(), map.heights().to_vec());
        let to_grid = |v: Vec3| {
            Vec3::new(
                v.x / sf_render::std_camera::CELL_SIZE,
                v.z / sf_render::std_camera::CELL_SIZE,
                v.y / sf_render::std_camera::HEIGHT_UNIT,
            )
        };
        sf_render::std_camera::ray_vs_heightfield(&grid, to_grid(eye), to_grid(dir), 0.0)
    }

    /// The ground point a viewport point grabs (renderer space): the camera's ray at the height of
    /// the cell it hits. The camera drags keep this exact point under the pointer
    /// ([`OrbitCamera::pan_pinned`], [`OrbitCamera::rotate_pinned`]).
    pub fn pick_point(&self, pos: egui::Pos2, rect: Rect) -> Option<Vec3> {
        let map = self.map.as_ref()?;
        let (w, h) = (rect.width().max(1.0), rect.height().max(1.0));
        let grid = HeightGrid::new(map.side(), map.heights().to_vec());
        self.camera.ground_point(
            [pos.x - rect.min.x, pos.y - rect.min.y],
            [w as u32, h as u32],
            &grid,
        )
    }

    /// Rebuild [`TerrainEditor::tile_names`] when the install's art opened after the map did (the
    /// ground names come from the shipped texture blocks, [`tilenames`]).
    pub(crate) fn refresh_tile_names(&mut self) {
        let has_art = self.art.is_some();
        if self.tile_names.is_some() && has_art == self.names_with_art {
            return;
        }
        let Some(map) = self.map.as_ref() else {
            return;
        };
        self.tile_names = Some(TileNames::build(map.document(), self.art.as_deref()));
        self.names_with_art = has_art;
        self.swatches.clear();
    }

    /// The four viewport corners as cells of the map, for the minimap's footprint; `None` when
    /// the pointer-sized view does not see the ground in all four corners.
    fn view_footprint(&self) -> Option<[[f32; 2]; 4]> {
        let rect = self.viewport_rect?;
        let (w, h) = (rect.width().max(1.0), rect.height().max(1.0));
        let map = self.map.as_ref()?;
        let grid = HeightGrid::new(map.side(), map.heights().to_vec());
        let side = f32::from(map.side());
        let corners = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)];
        let mut points = [[0.0f32; 2]; 4];
        for (i, (px, py)) in corners.iter().enumerate() {
            let point = self
                .camera
                .ground_point([*px, *py], [w as u32, h as u32], &grid)?;
            let x = (point.x / sf_render::std_camera::CELL_SIZE).clamp(0.0, side);
            let y = (point.z / sf_render::std_camera::CELL_SIZE).clamp(0.0, side);
            if let Some(slot) = points.get_mut(i) {
                *slot = [x, y];
            }
        }
        Some(points)
    }
}

/// The centre of the Map tab: the 3-D map and its input, allocated from the space `ui` gives it.
///
/// Right-drag turns about the ground point under the pointer at the press, middle-drag moves the
/// map so that point stays exactly under the pointer, the wheel zooms and a left drag carries the
/// active tool ([`Tool`]). The rectangle goes to [`TerrainEditor::viewport_rect`] for the shell's
/// scene.
pub fn viewport(ui: &mut egui::Ui, state: &mut TerrainEditor) -> ViewportResponse {
    let (rect, response) =
        ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    state.viewport_rect = Some(rect);
    let mut out = ViewportResponse::new(rect);
    if state.map.is_none() {
        // The shell draws the "Open a map…" hint and button over this empty rectangle.
        return out;
    }
    let (w, h) = (rect.width().max(1.0) as u32, rect.height().max(1.0) as u32);
    let pixel = |pos: egui::Pos2| (pos.x - rect.min.x, pos.y - rect.min.y);
    let cursor = ui.input(|i| i.pointer.latest_pos());
    let hover = response.hover_pos();
    if let Some(pos) = hover {
        state.hover = state.pick(pos, rect);
    } else if !response.dragged() {
        state.hover = None;
    }
    // The wheel: a zoom factor from the wheel's scroll (egui 0.37 reports it as a smooth
    // scroll delta; a notch is about 50 points).
    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.0 {
            state.camera.zoom((-scroll * 0.002).exp());
            out.camera_moved = true;
        }
    }
    // The drags: the right button turns about the grabbed ground point, the middle moves the map
    // by exactly the dragged path, the left carries the tool.
    let delta = cursor
        .zip(state.last_pointer)
        .map_or(egui::Vec2::ZERO, |(now, last)| now - last);
    state.last_pointer = cursor;
    if response.drag_started_by(egui::PointerButton::Secondary) {
        state.drag = Some(Drag::Orbit);
        state.drag_pivot = hover.and_then(|pos| state.pick_point(pos, rect));
        state.drag_press = hover;
    } else if response.drag_started_by(egui::PointerButton::Middle) {
        state.drag = Some(Drag::Pan);
        state.drag_pivot = hover.and_then(|pos| state.pick_point(pos, rect));
        state.drag_press = hover;
    } else if response.drag_started_by(egui::PointerButton::Primary)
        && (state.pointer_taken || state.tool_released)
    {
        // The left drag belongs to the selector (EDITOR-PLACE-01): it moves the selected entity
        // and never touches the ground.
    } else if response.drag_started_by(egui::PointerButton::Primary) {
        state.drag = Some(Drag::Brush);
        // The water tool acts on a click, never on a drag (a drag would place a body per frame);
        // Measure does not touch the ground at all. The first step goes through the drag branch
        // below, so one frame is one step and never two.
    } else if response.clicked()
        && state.tool == Tool::Water
        && !state.pointer_taken
        && !state.tool_released
    {
        if let Some(cell) = state.hover {
            state.water_click(cell.0, cell.1);
        }
    } else if response.clicked()
        && state.tool == Tool::Measure
        && !state.pointer_taken
        && !state.tool_released
    {
        if let Some(cell) = state.hover {
            state.measure_click(cell);
        }
    }
    match state.drag {
        Some(Drag::Orbit) => {
            if delta.x != 0.0 || delta.y != 0.0 {
                let turned = match (state.drag_pivot, state.drag_press) {
                    (Some(pivot), Some(press)) => {
                        let (px, py) = pixel(press);
                        state
                            .camera
                            .rotate_pinned(pivot, [delta.x, delta.y], [px, py], [w, h])
                    }
                    _ => {
                        state.camera.rotate(delta.x, delta.y);
                        true
                    }
                };
                out.camera_moved |= turned;
            }
        }
        Some(Drag::Pan) => {
            let moved = match (state.drag_pivot, cursor) {
                (Some(ground), Some(now)) => {
                    let (px, py) = pixel(now);
                    state.camera.pan_pinned(ground, [px, py], [w, h])
                }
                _ => {
                    state.camera.pan(delta.x, delta.y);
                    true
                }
            };
            state
                .camera
                .clamp_target(state.map.as_ref().map(OpenMap::side));
            out.camera_moved |= moved && (delta.x != 0.0 || delta.y != 0.0);
        }
        Some(Drag::Brush) => {
            if let Some(cell) = state
                .hover
                .filter(|_| !matches!(state.tool, Tool::Water | Tool::Measure))
            {
                // The step is the frame's own elapsed time, clamped so a frozen window's long
                // gap cannot jump the ground. A fixed 1/20 s per frame made the rate depend on
                // the frame rate (EDT-09); `RAISE_UNITS_PER_SECOND` is the stated rate now.
                let dt = ui.input(|input| input.stable_dt).clamp(0.0, 0.1);
                state.brush_step(cell.0, cell.1, dt);
            }
        }
        None => {}
    }
    if response.drag_stopped() || (state.drag == Some(Drag::Brush) && !response.dragged()) {
        if state.drag == Some(Drag::Brush) {
            state.end_stroke();
        }
        state.drag = None;
        state.drag_pivot = None;
        state.drag_press = None;
    }
    if state.tool == Tool::Measure && !state.tool_released && !state.pointer_taken {
        if let Some(ends) = state.measure {
            draw_measure(ui, rect, state, ends);
        }
    }
    out.edited = std::mem::take(&mut state.edited_frame);
    out
}

/// Draw the measure tool's two ends, the line between them and its distance (UX-15), over the
/// viewport. Nothing on the map changes; the line is egui's own shape, so it disappears with the
/// frame.
fn draw_measure(ui: &egui::Ui, rect: Rect, state: &TerrainEditor, ends: ((u16, u16), (u16, u16))) {
    let (from, to) = ends;
    let Some(a) = cell_screen(state, from, rect) else {
        return;
    };
    let Some(b) = cell_screen(state, to, rect) else {
        return;
    };
    let theme = crate::ui::style::EMBER_FORGE;
    let painter = ui.painter_at(rect);
    painter.line_segment([a, b], egui::Stroke::new(2.0, theme.accent));
    for (point, label) in [(a, "A"), (b, "B")] {
        painter.circle_filled(point, 4.0, theme.accent);
        painter.circle_stroke(point, 7.0, egui::Stroke::new(1.0, theme.accent));
        painter.text(
            point + egui::vec2(9.0, -9.0),
            egui::Align2::LEFT_BOTTOM,
            label,
            egui::FontId::proportional(12.0),
            theme.accent,
        );
    }
    let steps = TerrainEditor::measure_steps(from, to);
    let line = format!(
        "{steps} steps · ({}, {}) → ({}, {})",
        from.0, from.1, to.0, to.1
    );
    let galley = painter.layout_no_wrap(line, egui::FontId::proportional(12.0), theme.text);
    let at = a + (b - a) * 0.5 + egui::vec2(8.0, -18.0);
    let box_rect = egui::Rect::from_min_size(at, galley.size()).expand(5.0);
    painter.rect_filled(box_rect, 4.0, theme.scrim);
    painter.rect_stroke(
        box_rect,
        4.0,
        egui::Stroke::new(1.0, theme.line_strong),
        egui::StrokeKind::Inside,
    );
    painter.galley(at, galley, theme.text);
}

/// A cell's ground point on the viewport, in points (top-left origin of the window). `None` when
/// the cell is behind the eye or outside the viewport's rectangle. The measure line and the lint
/// marks read it.
pub fn cell_screen(state: &TerrainEditor, cell: (u16, u16), rect: Rect) -> Option<egui::Pos2> {
    let map = state.map.as_ref()?;
    let height = map.height(cell.0, cell.1).unwrap_or(0);
    let world = Vec3::new(
        (f32::from(cell.0) + 0.5) * sf_render::std_camera::CELL_SIZE,
        f32::from(height) * sf_render::std_camera::HEIGHT_UNIT,
        (f32::from(cell.1) + 0.5) * sf_render::std_camera::CELL_SIZE,
    );
    let size = [rect.width().max(1.0) as u32, rect.height().max(1.0) as u32];
    let (x, y) = state.camera.screen_of(world, size)?;
    let point = egui::pos2(rect.min.x + x, rect.min.y + y);
    rect.contains(point).then_some(point)
}

/// The minimap picture in `rect`, with the camera's footprint and a click to jump the camera.
/// `None` while no map is open or the picture could not be built. The Map tab floats it over the
/// viewport's top-right corner (UX-15, [`crate::ui::map_tab`]).
pub fn minimap_in(ui: &mut egui::Ui, rect: Rect, state: &mut TerrainEditor) -> Option<[f32; 2]> {
    state.map.as_ref()?;
    state.ensure_minimap_picture(ui.ctx());
    let texture = state.minimap_picture.clone()?;
    let response = ui.interact(
        rect,
        ui.scope_id().with("minimap-picture"),
        egui::Sense::click(),
    );
    let painter = ui.painter_at(rect);
    painter.image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        crate::ui::style::EMBER_FORGE.white,
    );
    painter.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.0, crate::ui::style::EMBER_FORGE.line),
        egui::StrokeKind::Inside,
    );
    // The camera's own footprint on the map, as a quadrilateral of the four viewport corners.
    let cell_to_point = |cell: [f32; 2]| {
        let side = state
            .map
            .as_ref()
            .map(|m| f32::from(m.side()))
            .unwrap_or(1.0)
            .max(1.0);
        egui::pos2(
            rect.min.x + cell[0] / side * rect.width(),
            rect.min.y + cell[1] / side * rect.height(),
        )
    };
    if let Some(corners) = state.view_footprint() {
        let painted: Vec<egui::Pos2> = corners.iter().map(|c| cell_to_point(*c)).collect();
        for i in 0..painted.len() {
            let a = painted.get(i).copied();
            let b = painted.get((i + 1) % painted.len()).copied();
            if let (Some(a), Some(b)) = (a, b) {
                painter.line_segment(
                    [a, b],
                    egui::Stroke::new(1.5, crate::ui::style::EMBER_FORGE.accent),
                );
            }
        }
    } else if state.map.is_some() {
        // A view that does not see the ground in all four corners: mark its centre.
        let target = state.camera.target;
        let side = state
            .map
            .as_ref()
            .map(|m| f32::from(m.side()))
            .unwrap_or(1.0)
            .max(1.0);
        let centre = cell_to_point([target[0].clamp(0.0, side), target[1].clamp(0.0, side)]);
        painter.circle_stroke(
            centre,
            5.0,
            egui::Stroke::new(1.5, crate::ui::style::EMBER_FORGE.accent),
        );
    }
    if response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let side = state
                .map
                .as_ref()
                .map(|m| f32::from(m.side()))
                .unwrap_or(1.0)
                .max(1.0);
            return Some(minimap_point_to_cell(pos, rect, side));
        }
    }
    response.on_hover_text("Click to move the camera there");
    None
}

/// The map cell (x, y, fractional) under a point of the minimap picture: the picture spans the
/// whole `side` x `side` map, north-up with y growing down the picture, and a point outside it
/// is clamped to the nearest edge.
pub fn minimap_point_to_cell(pos: egui::Pos2, rect: egui::Rect, side: f32) -> [f32; 2] {
    let u = ((pos.x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0);
    let v = ((pos.y - rect.min.y) / rect.height().max(1.0)).clamp(0.0, 1.0);
    [u * side, v * side]
}

/// An `X,Y` cell pair from a scripted step.
/// Where a map is saved when no project is: `target/editor-out` when the editor runs from a
/// source checkout (a `Cargo.toml` in the working directory; `target/` is ignored by git, and the
/// repository must never hold game data), else `<temp>/openforce-editor`.
pub fn scratch_dir() -> PathBuf {
    match std::env::current_dir() {
        Ok(cwd) if cwd.join("Cargo.toml").is_file() => cwd.join("target").join("editor-out"),
        _ => std::env::temp_dir().join("openforce-editor"),
    }
}

fn parse_cell(text: &str) -> Result<(u16, u16), String> {
    let (x, y) = text
        .split_once(',')
        .ok_or_else(|| format!("a cell step needs X,Y: '{text}'"))?;
    let x: u16 = x.trim().parse().map_err(|_| format!("bad cell x '{x}'"))?;
    let y: u16 = y.trim().parse().map_err(|_| format!("bad cell y '{y}'"))?;
    Ok((x, y))
}

/// The camera a step names: `X,Y,DIST` — the cell the eye looks at and how far away it stands,
/// in world units (one cell is `CELL_SIZE`). `X`/`Y` may be fractional so a close-up can sit
/// between cells.
///
/// This is the parser `shell::Step::Camera` needs: the shell calls
/// [`TerrainEditor::set_camera`] with its three numbers.
pub fn parse_camera(text: &str) -> Result<(f32, f32, f32), String> {
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    let (Some(x), Some(y), Some(distance)) = (parts.first(), parts.get(1), parts.get(2)) else {
        return Err(format!("camera needs X,Y,DIST: '{text}'"));
    };
    let number = |s: &str, what: &str| -> Result<f32, String> {
        let v: f32 = s.parse().map_err(|_| format!("camera: bad {what} '{s}'"))?;
        if v.is_finite() {
            Ok(v)
        } else {
            Err(format!("camera: {what} is not a number: '{s}'"))
        }
    };
    Ok((
        number(x, "x")?,
        number(y, "y")?,
        number(distance, "distance")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::brush::BrushKind;
    use crate::terrain::tilenames::Pickable;
    use sf_render::terrain_blend::Ground;

    /// The scene's footprint is reported only for the height brush, and a scripted cell stands in
    /// for the pointer a capture does not have.
    #[test]
    fn the_brush_footprint_follows_the_height_tool_and_the_pointer() {
        let mut editor = TerrainEditor::new();
        assert_eq!(editor.brush_preview(), None, "no map, no pointer");
        editor.apply_step("hover=20,30").expect("a scripted cell");
        assert_eq!(
            editor.brush_preview(),
            Some(((20, 30), editor.brush.radius))
        );
        editor.apply_step("tool=paint").expect("the paint tool");
        assert_eq!(
            editor.brush_preview(),
            Some(((20, 30), editor.paint.radius)),
            "r70: the paint brush shows its own ring"
        );
        editor.apply_step("tool=water").expect("the water tool");
        assert_eq!(editor.brush_preview(), None, "water has no brush ring");
        editor.apply_step("tool=paint").expect("the paint tool");
        editor.apply_step("hover=20,30").expect("a scripted cell");
        assert_eq!(editor.tool, Tool::Height, "the step brings the height tool");
        // A real hover wins over the scripted cell.
        editor.hover = Some((5, 6));
        assert_eq!(editor.brush_preview(), Some(((5, 6), editor.brush.radius)));
        editor.apply_step("hover=none").expect("clear");
        editor.hover = None;
        assert_eq!(editor.brush_preview(), None);
    }

    #[test]
    fn a_new_editor_has_no_map_and_saves_nothing() {
        let mut editor = TerrainEditor::new();
        assert!(!editor.has_map());
        assert!(!editor.is_dirty());
        let scratch = editor.default_save_path(None);
        assert!(scratch.ends_with("edited.map"));
        assert!(scratch.starts_with(scratch_dir()));
        assert_eq!(
            editor.default_save_path(Some(Path::new("proj"))),
            Path::new("proj").join("maps").join("edited.map")
        );
        assert!(editor.save(Path::new("nowhere.map")).is_err());
        let wanted = editor.take_wanted();
        assert!(!wanted.rebuild_scene);
    }

    #[test]
    fn undo_without_a_map_says_so() {
        let mut editor = TerrainEditor::new();
        editor.undo();
        assert_eq!(editor.notice.as_deref(), Some("Nothing to undo"));
        editor.redo();
        assert_eq!(editor.notice.as_deref(), Some("Nothing to redo"));
        editor.tool = Tool::Paint;
        editor.undo();
        assert_eq!(editor.notice.as_deref(), Some("Nothing to undo"));
    }

    #[test]
    fn the_tools_are_all_reachable_and_the_default_is_the_height_brush() {
        let editor = TerrainEditor::new();
        assert_eq!(editor.tool, Tool::Height);
        assert_eq!(
            Tool::ALL,
            [Tool::Height, Tool::Paint, Tool::Water, Tool::Measure],
            "the ground tools; Select, Place, Start points and Portals are the strip's \
             (EDITOR-PLACE-07)"
        );
        for tool in Tool::ALL {
            assert!(!tool.label().is_empty());
            assert!(!tool.hint().is_empty());
        }
        assert_eq!(OverlayMode::default(), OverlayMode::None);
        assert!(!OverlayMode::Passability.label().is_empty());
    }

    /// The starting-buildings tool is gone (UX-15): its scripted steps are not terrain steps at
    /// all now, and the Tools enum has no Start variant. (Retires the old test that pinned the
    /// "starting buildings are placed from the Buildings palette now" message: the message and the
    /// path it explained were both removed, so the step is simply unknown.)
    #[test]
    fn the_start_tool_is_gone_from_the_scripted_vocabulary() {
        let mut editor = TerrainEditor::new();
        assert_eq!(
            editor.apply_step("tool=start").expect_err("refused"),
            "no terrain tool 'start'"
        );
        assert_eq!(
            editor
                .apply_step("tool=startbuildings")
                .expect_err("refused"),
            "no terrain tool 'startbuildings'"
        );
        // The live tools still answer, and a scripted pick makes the tool the pointer's own.
        editor.apply_step("tool=paint").expect("paint tool");
        assert_eq!(editor.tool, Tool::Paint);
        assert!(!editor.tool_released, "a scripted pick activates the tool");
    }

    /// The measure tool counts the walk grid's steps (MAP-01-08: each of the eight neighbours is
    /// one step, so the larger coordinate difference is the count) and changes nothing.
    #[test]
    fn the_measure_line_counts_walk_steps() {
        let mut editor = TerrainEditor::new();
        assert_eq!(editor.measure_line(), None);
        editor.measure_click((10, 10));
        assert_eq!(editor.measure, Some(((10, 10), (10, 10))));
        editor.measure_click((13, 14));
        assert_eq!(TerrainEditor::measure_steps((10, 10), (13, 14)), 4);
        assert_eq!(TerrainEditor::measure_steps((14, 10), (10, 13)), 4);
        let line = editor.measure_line().expect("a line");
        assert!(line.contains("4 cells apart"), "{line}");
        assert!(line.contains("(10, 10) to (13, 14)"), "{line}");
        assert!(editor.apply_step("measure=none").is_ok());
        assert_eq!(editor.measure, None);
        assert!(editor.apply_step("tool=measure").is_ok());
        assert_eq!(editor.tool, Tool::Measure);
    }

    #[test]
    fn a_scripted_tool_step_selects_the_tool_and_refuses_unknown_names() {
        let mut editor = TerrainEditor::new();
        editor.apply_step("tool=paint").expect("paint tool");
        assert_eq!(editor.tool, Tool::Paint);
        editor.apply_step("tool=water").expect("water tool");
        assert_eq!(editor.tool, Tool::Water);
        editor.apply_step("tool=height").expect("height tool");
        assert_eq!(editor.tool, Tool::Height);
        editor.apply_step("view=tiles").expect("tiles view");
        assert_eq!(editor.mode, ViewMode::Tiles);
        editor.apply_step("overlay=passability").expect("overlay");
        assert_eq!(editor.overlay, OverlayMode::Passability);
        editor.apply_step("tile=7").expect("tile id");
        assert_eq!(editor.paint.tile, 7);
        editor.apply_step("lint").expect("lint runs");
        for bad in [
            "tool=dig",
            "view=sideways",
            "overlay=fog",
            "tile=x",
            "paint=1",
            "bogus",
        ] {
            assert!(editor.apply_step(bad).is_err(), "{bad} must be refused");
        }
    }

    /// The tile view is one checkbox now: turning it on shows the tile scene, brings the paint
    /// tool and asks the shell for a new scene; turning it off returns to the textured map. The
    /// scripted `view=` step drives the same switch.
    #[test]
    fn the_tile_view_is_one_switch_that_brings_the_paint_tool() {
        let mut editor = TerrainEditor::new();
        assert!(!editor.show_tiles());
        editor.set_show_tiles(true);
        assert!(editor.show_tiles());
        assert_eq!(editor.tool, Tool::Paint, "the id picker is where you look");
        assert!(editor.take_wanted().rebuild_scene);
        editor.set_show_tiles(true);
        assert!(
            !editor.take_wanted().rebuild_scene,
            "no change, no scene rebuild"
        );
        editor.apply_step("view=textured").expect("textured view");
        assert!(!editor.show_tiles());
        assert!(editor.take_wanted().rebuild_scene);
        editor
            .apply_step("view=tiles")
            .expect("the scripted step still works");
        assert!(editor.show_tiles());
    }

    /// The inspector's tool section draws the active tool's settings with no fold between them and
    /// the top (UX-15: the "Map painting" fold is gone), and the map-wide view switch is the
    /// inspector's lower section.
    #[test]
    fn the_tool_options_draw_without_a_fold() {
        let mut editor = TerrainEditor::new();
        let ctx = egui::Context::default();
        let text = |editor: &mut TerrainEditor, settings: bool| -> Vec<String> {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                if settings {
                    let _ = crate::terrain::panels::map_settings(ui, editor);
                } else {
                    let _ = crate::terrain::panels::tool_options(ui, editor);
                }
            });
            let text: Vec<String> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_string()),
                    _ => None,
                })
                .collect();
            output.textures_delta.clear();
            text
        };
        // Sculpt is the default ground tool: its brush row and sliders stand at the top.
        let options = text(&mut editor, false);
        assert!(
            options.iter().any(|line| line.contains("Size (cells)")),
            "the height brush's settings draw: {options:?}"
        );
        // Select (a released tool) points at the strip. What a click does is the inspector's
        // tool text, drawn once above these options (it stood three times, edfix27), so it
        // is not repeated here.
        editor.tool_released = true;
        let options = text(&mut editor, false);
        assert!(
            options.iter().any(|line| line.contains("Pick a tool")),
            "the select hint draws: {options:?}"
        );
        assert!(
            !options.iter().any(|line| line.contains("Shift+click")),
            "the click help is not repeated: {options:?}"
        );
        // The view switch draws in the tab's toolbar alone: one view toggle (EDAUD-38 — it
        // stood in the tool options once (edfix27), then in the map settings beside the
        // toolbar's own).
        let settings = text(&mut editor, true);
        assert!(
            !settings.iter().any(|line| line == "Textured"),
            "the view switch stays in the toolbar, not the map settings: {settings:?}"
        );
    }

    #[test]
    fn a_brush_stroke_undoes_and_redoes_on_a_corpus_map() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let path = PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        if !path.is_file() {
            eprintln!("skipped: Greyfell absent");
            return;
        }
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        assert!(editor.lint.is_some(), "the lint runs when a map opens");
        assert!(editor.tile_table.is_some());
        assert!(editor.passability.is_some());
        editor.brush.kind = BrushKind::Raise;
        editor.brush.radius = 4.0;
        editor.brush.strength = 1.0;
        let side = editor.map.as_ref().map(OpenMap::side).unwrap_or(0);
        let (x, y) = (side / 2, side / 2);
        let before = editor
            .map
            .as_ref()
            .and_then(|m| m.height(x, y))
            .unwrap_or(0);
        editor.brush_step(x, y, 0.2);
        editor.end_stroke();
        // The project History gets one named step per committed edit (UX-06).
        let steps = editor.steps.take();
        assert_eq!(steps.len(), 1, "one stroke, one step");
        assert_eq!(steps[0].owner(), crate::ui::history::Owner::MapTerrain);
        assert!(
            steps[0].name().contains("cell") && !steps[0].name().contains("cell(s)"),
            "{}",
            steps[0].name()
        );
        let after = editor
            .map
            .as_ref()
            .and_then(|m| m.height(x, y))
            .unwrap_or(0);
        assert!(
            after > before,
            "the brush raised the cell: {before} -> {after}"
        );
        assert_eq!(editor.history.undo_len(), 1);
        editor.undo();
        let undone = editor
            .map
            .as_ref()
            .and_then(|m| m.height(x, y))
            .unwrap_or(0);
        assert_eq!(undone, before, "undo restores the cell");
        editor.redo();
        let redone = editor
            .map
            .as_ref()
            .and_then(|m| m.height(x, y))
            .unwrap_or(0);
        assert_eq!(redone, after, "redo reapplies the stroke");
        assert!(
            editor.steps.take().is_empty(),
            "an undo and a redo are not new steps"
        );
    }

    #[test]
    fn a_paint_stroke_changes_the_tile_layer_and_undoes_in_paint_mode() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let path = PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        if !path.is_file() {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        let table = editor.tile_table.clone().expect("a tile table");
        let (x, y) = (23u16, 29u16);
        let before = editor
            .map
            .as_ref()
            .and_then(|m| m.tiles().get(x, y))
            .expect("inside");
        let tile = (0..=254u8)
            .find(|t| *t != before && table.is_defined(*t))
            .expect("a defined tile differs");
        editor.tool = Tool::Paint;
        editor.paint = PaintBrush { tile, radius: 2.0 };
        editor.brush_step(x, y, 0.1);
        editor.end_stroke();
        assert_eq!(editor.paint_history.undo_len(), 1);
        assert_eq!(
            editor.map.as_ref().and_then(|m| m.tiles().get(x, y)),
            Some(tile)
        );
        assert!(editor.is_dirty());
        editor.undo();
        assert_eq!(
            editor.map.as_ref().and_then(|m| m.tiles().get(x, y)),
            Some(before),
            "a paint undo restores the tile"
        );
        editor.redo();
        assert_eq!(
            editor.map.as_ref().and_then(|m| m.tiles().get(x, y)),
            Some(tile)
        );
    }

    #[test]
    fn the_water_tool_raises_a_body_and_undoes_the_level() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let path = PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        if !path.is_file() {
            eprintln!("skipped: Greyfell absent");
            return;
        }
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        editor.run_lint();
        assert!(
            editor.apply_step("tool=water").is_ok(),
            "the water tool is selectable"
        );
        editor.refresh_water();
        assert!(!editor.water_bodies.is_empty(), "Greyfell names water");
        let body = editor.water_bodies.first().copied().expect("a body");
        assert!(body.cells > 0, "the body floods cells: {body:?}");
        assert_eq!(editor.selected_water, None);
        assert!(editor.apply_step("water=select:0").is_ok());
        let level_before = editor
            .water_bodies
            .first()
            .map(|b| b.level)
            .expect("the body");
        editor.adjust_water_level(0, 20);
        editor.refresh_water();
        let raised = editor.water_bodies.first().copied().expect("the body");
        assert_eq!(raised.level, level_before + 20, "the level follows");
        assert!(raised.cells >= body.cells, "more ground is under the water");
        assert!(editor.is_dirty());
        assert!(editor.map.as_ref().is_some_and(OpenMap::water_changed));
        assert_eq!(editor.water_history.undo_len(), 1);
        editor.undo();
        assert_eq!(
            editor
                .map
                .as_ref()
                .and_then(|m| m.water().source(0))
                .map(|s| s.depth),
            Some(body.depth),
            "undo restores the depth"
        );
        editor.redo();
        assert_eq!(
            editor
                .map
                .as_ref()
                .and_then(|m| m.water().source(0))
                .map(|s| s.depth),
            Some(raised.depth),
            "redo reapplies it"
        );
        assert!(editor.apply_step("water=lower:20").is_ok());
        assert!(editor.apply_step("water=bogus").is_err());
    }

    #[test]
    fn the_climate_camera_and_minimap_steps_are_reachable() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let path = PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        if !path.is_file() {
            eprintln!("skipped: Greyfell absent");
            return;
        }
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        // The climate: the map's own, a named and a numbered preview, refused names named.
        assert!(editor.apply_step("climate=Storm").is_ok());
        assert_eq!(editor.climate, climate::ClimateChoice::Type(2));
        assert_eq!(
            editor.map.as_ref().and_then(|m| m.climate_type()),
            Some(2),
            "the viewport draws the pick"
        );
        assert!(
            editor.want.rebuild_scene,
            "a climate change rebuilds the scene"
        );
        assert!(editor.apply_step("climate=0").is_ok());
        assert_eq!(editor.climate, climate::ClimateChoice::Type(0));
        assert!(editor.apply_step("climate=map").is_ok());
        assert_eq!(editor.climate, climate::ClimateChoice::Map);
        assert!(editor.apply_step("climate=12").is_err());
        assert!(editor.apply_step("climate=Monsoon").is_err());
        // The camera: a close-up over a cell.
        assert!(
            editor.apply_step("camera:140,90,40").is_err(),
            "the step is camera=X,Y,DIST"
        );
        assert!(editor.apply_step("camera=140,90,40").is_ok());
        assert!((editor.camera.target[0] - 140.0).abs() < 1e-3);
        assert!((editor.camera.target[1] - 90.0).abs() < 1e-3);
        assert!((editor.camera.distance - 40.0).abs() < 1e-3);
        assert_eq!(parse_camera("1.5,2,3").map(|v| v.2), Ok(3.0));
        assert!(parse_camera("1,2").is_err(), "the distance is required");
        assert!(parse_camera("1,2,nan").is_err(), "a non-number is refused");
        // The minimap: Greyfell carries none, so the step builds a new overview that a save adds
        // (r60: the game paints a chunk-less minimap flat blue). The palette rule needs no art.
        assert!(editor.apply_step("minimap=palette").is_ok());
        assert!(editor
            .map
            .as_ref()
            .is_some_and(|m| m.generated_minimap().is_some()));
        // The shaded rule is the default; a step can name it or an older one back.
        assert!(editor.apply_step("minimap=shaded").is_ok());
        assert_eq!(editor.minimap_rule, minimap::MinimapRule::Shaded);
        assert!(editor.apply_step("minimap=textures").is_ok());
        assert_eq!(editor.minimap_rule, minimap::MinimapRule::Textures);
        assert!(editor.apply_step("minimap=bogus").is_err());
    }

    #[test]
    fn the_camera_step_is_bounded_to_the_map() {
        let mut editor = TerrainEditor::new();
        editor.set_camera(f32::NAN, 4.0, 10.0);
        assert!(editor.camera.distance.is_finite());
        editor.set_camera(10_000.0, -500.0, 1.0);
        assert!(editor.camera.distance >= crate::terrain::camera::MIN_DISTANCE);
        assert!(editor.camera.target[0].is_finite() && editor.camera.target[1].is_finite());
    }

    /// The corpus path the editor tests use, or `None` when the corpus is absent.
    fn greyfell() -> Option<PathBuf> {
        let root = std::env::var_os("SPELLFORCE_CORPUS")?;
        let path = PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        path.is_file().then_some(path)
    }

    #[test]
    fn undo_and_redo_walk_the_maps_edits_across_tools() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        let (x, y) = (40u16, 40u16);
        let height_before = editor
            .map
            .as_ref()
            .and_then(|m| m.height(x, y))
            .unwrap_or(0);
        editor.tool = Tool::Height;
        editor.brush.kind = BrushKind::Raise;
        editor.brush.radius = 3.0;
        editor.brush.strength = 1.0;
        editor.brush_step(x, y, 0.2);
        editor.end_stroke();
        let height_after = editor
            .map
            .as_ref()
            .and_then(|m| m.height(x, y))
            .unwrap_or(0);
        assert!(height_after > height_before);

        let table = editor.tile_table.clone().expect("a tile table");
        let tile_before = editor
            .map
            .as_ref()
            .and_then(|m| m.tiles().get(x, y))
            .expect("inside");
        let painted = (0..=254u8)
            .find(|t| *t != tile_before && table.is_defined(*t))
            .expect("another defined tile");
        editor.tool = Tool::Paint;
        editor.paint = PaintBrush {
            tile: painted,
            radius: 2.0,
        };
        editor.brush_step(x, y, 0.1);
        editor.end_stroke();

        assert_eq!(editor.last_edit(), Some(EditKind::Tiles));
        assert!(editor.can_undo() && !editor.can_redo());
        // The last edit was the tile stroke, so undo takes it even though the tool is Paint and
        // the height stroke is older.
        assert!(editor.undo());
        assert_eq!(
            editor.map.as_ref().and_then(|m| m.tiles().get(x, y)),
            Some(tile_before)
        );
        assert_eq!(editor.last_edit(), Some(EditKind::Heights));
        assert!(editor.undo());
        assert_eq!(
            editor.map.as_ref().and_then(|m| m.height(x, y)),
            Some(height_before)
        );
        assert!(!editor.can_undo());
        assert!(editor.can_redo());
        assert!(editor.redo());
        assert_eq!(
            editor.map.as_ref().and_then(|m| m.height(x, y)),
            Some(height_after)
        );
        assert!(editor.redo());
        assert_eq!(
            editor.map.as_ref().and_then(|m| m.tiles().get(x, y)),
            Some(painted)
        );
        assert!(!editor.can_redo());
        // A fresh edit drops the redo branch.
        editor.stroke_start = None;
        editor.brush_step(x + 4, y, 0.1);
        editor.end_stroke();
        assert!(!editor.can_redo(), "a new stroke abandons the redo branch");
    }

    #[test]
    fn the_ground_step_picks_a_named_ground_and_its_tile() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        let names = editor.tile_names.clone().expect("the map's names");
        let first = *names.pickable().first().expect("a paintable ground");
        let label = names.ground_label(first.row());
        assert!(!label.is_empty());
        editor
            .apply_step(&format!("ground={label}"))
            .expect("the ground step takes the label");
        assert_eq!(editor.paint.tile, first.tile);
        assert_eq!(editor.tool, Tool::Paint);
        assert!(editor
            .apply_step(&format!("ground={}", first.row()))
            .is_ok());
        assert!(editor.apply_step("ground=no such ground").is_err());
        // The textured view's picker offers every paintable ground; the tile view keeps the ids.
        editor.mode = ViewMode::Textured;
        assert!(!names.pickable().is_empty());
        assert!(names.tile_name(first.tile).len() > 1);
        assert!(!names.tile_tooltip(first.tile).is_empty());
    }

    #[test]
    fn a_placed_water_body_undoes_and_redoes() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        editor.refresh_water();
        let before = editor.water_bodies.len();
        // The seed guard refuses a body the game would drop (MAP-01-10): take the first cell the
        // guard allows and stand the body there.
        let side = editor.map.as_ref().expect("a map").side();
        let legal = |editor: &mut TerrainEditor, skip: &[(u16, u16)]| {
            let mut found = None;
            // Each probe floods the map, so the scan walks a coarse grid, not every cell.
            for y in (0..side).step_by(23) {
                for x in (0..side).step_by(23) {
                    if skip.contains(&(x, y)) {
                        continue;
                    }
                    if editor.water_seed_problem(side, x, y).is_none() {
                        found = Some((x, y));
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            found.expect("a cell the game floods from")
        };
        // The panel's "Place a body" arms the tool; the next ground click places it.
        let (x, y) = legal(&mut editor, &[]);
        editor.pending_water = Some((30, 0));
        editor.water_click(x, y);
        assert_eq!(editor.water_bodies.len(), before + 1);
        assert_eq!(editor.last_edit(), Some(EditKind::Water));
        assert_eq!(editor.selected_water, Some(before));
        assert!(editor.can_undo());
        assert_eq!(
            editor
                .map
                .as_ref()
                .and_then(|m| m.water().source(before))
                .map(|s| (s.x, s.y, s.depth)),
            Some((x, y, 30))
        );
        assert!(editor.is_dirty());
        // Undo takes the body out again; redo puts it back at its index.
        assert!(editor.undo());
        assert_eq!(
            editor.map.as_ref().map(|m| m.water().len()),
            Some(before),
            "undo removes the placed body"
        );
        assert!(editor.redo());
        assert_eq!(
            editor
                .map
                .as_ref()
                .and_then(|m| m.water().source(before))
                .map(|s| (s.x, s.y, s.depth)),
            Some((x, y, 30)),
            "redo places it again, unchanged"
        );
        // The scripted step reaches the same path.
        let more = editor.water_bodies.len();
        let (nx, ny) = legal(&mut editor, &[(x, y)]);
        editor
            .apply_step(&format!("water=add:{nx},{ny},25"))
            .expect("the add step takes a seed and a depth");
        assert_eq!(editor.water_bodies.len(), more + 1);
        // A seed the game would drop is refused with the rule in the notice (the map's border
        // band, the void, a cell an object stands on).
        let error = editor
            .try_place_water_body(0, 0, 10, 0)
            .expect_err("the border band is refused");
        assert!(error.contains("so it drops this body"), "{error}");
        assert!(editor.apply_step("water=add:70").is_err());
        assert!(editor.apply_step("water=add:9999,0,10").is_err());
    }

    /// r70: one gesture. A click on dry ground adds water there, a click on water selects it, and
    /// "Remove this water" is one undo entry.
    #[test]
    fn a_water_click_adds_on_land_selects_on_water_and_remove_undoes() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        editor.refresh_water();
        let before = editor.water_bodies.len();
        let side = editor.map.as_ref().expect("a map").side();
        let mut spot = None;
        'scan: for y in (0..side).step_by(23) {
            for x in (0..side).step_by(23) {
                if editor.water_seed_problem(side, x, y).is_none() {
                    spot = Some((x, y));
                    break 'scan;
                }
            }
        }
        let (x, y) = spot.expect("a cell the game floods from");
        editor.new_water_depth = 40;
        editor.water_click(x, y);
        assert_eq!(
            editor.water_bodies.len(),
            before + 1,
            "a click on land adds"
        );
        let added = before;
        assert_eq!(editor.selected_water, Some(added));
        // A second click on the same spot is now on water: it selects, adds nothing.
        editor.selected_water = None;
        assert_eq!(editor.water_body_at(x, y), Some(added));
        editor.water_click(x, y);
        assert_eq!(editor.water_bodies.len(), before + 1);
        assert_eq!(editor.selected_water, Some(added));
        // Remove: gone, undoable, redoable.
        editor.remove_water_body(added);
        assert_eq!(editor.water_bodies.len(), before);
        assert!(editor.undo());
        assert_eq!(editor.water_bodies.len(), before + 1, "undo brings it back");
        assert!(editor.redo());
        assert_eq!(editor.water_bodies.len(), before, "redo removes it again");
    }

    /// r70 speed: a water click reads the cached flood. Prints the per-click costs (before: one
    /// whole-map flood per click and per dragged frame; after: a cache lookup) and asserts the
    /// cached lookup is far cheaper than the flood it replaced.
    #[test]
    fn a_water_click_reads_the_cached_flood() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        editor.refresh_water();
        let flood = {
            let map = editor.map.as_ref().expect("a map");
            let started = std::time::Instant::now();
            for _ in 0..5 {
                let _ = water::flood(map.water(), map.side(), map.heights());
            }
            started.elapsed() / 5
        };
        let started = std::time::Instant::now();
        for _ in 0..1000 {
            let _ = editor.water_body_at(100, 100);
        }
        let lookup = started.elapsed() / 1000;
        eprintln!(
            "r70 timing: whole-map flood {flood:?} per click before; cached lookup {lookup:?}"
        );
        assert!(lookup < flood || flood.as_micros() < 50);
    }

    /// r70: painting the void over a placed building leaves its ground; the cell is marked red.
    #[test]
    fn painting_void_under_a_placed_thing_is_refused_and_marked() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        let map = editor.map.as_ref().expect("a map");
        let anchors = Anchors::from_map(map);
        let (x, y) = anchors
            .fixed
            .iter()
            .copied()
            .min()
            .expect("Greyfell has a start building");
        let before = map.tiles().get(x, y).expect("a tile");
        assert_ne!(before, 0, "the ground under a building is ground");
        editor.paint.tile = 0;
        editor.paint.radius = 2.0;
        editor.tool = Tool::Paint;
        editor.paint_step(x, y);
        editor.end_stroke();
        let after = editor.map.as_ref().and_then(|m| m.tiles().get(x, y));
        assert_eq!(after, Some(before), "the building's ground is kept");
        let (marks, _) = editor.refusal_marks();
        assert!(marks.contains(&(x, y)), "the refused cell is marked");
    }

    /// r70: the round trip - a body added, saved and read back is the same body, and the water
    /// chunk is the only thing the water edit changed.
    #[test]
    fn an_added_water_body_survives_save_and_reload() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        let side = editor.map.as_ref().expect("a map").side();
        let mut spot = None;
        'scan: for y in (0..side).step_by(23) {
            for x in (0..side).step_by(23) {
                if editor.water_seed_problem(side, x, y).is_none() {
                    spot = Some((x, y));
                    break 'scan;
                }
            }
        }
        let (x, y) = spot.expect("a cell the game floods from");
        editor.new_water_depth = 33;
        editor.water_click(x, y);
        let count = editor.water_bodies.len();
        let out = std::env::temp_dir().join("edterrain-r70-roundtrip.map");
        editor.save(&out).expect("saves");
        let mut again = TerrainEditor::new();
        again.open(&out).expect("the saved map opens");
        again.refresh_water();
        assert_eq!(again.water_bodies.len(), count);
        let last = again
            .map
            .as_ref()
            .and_then(|m| m.water().source(count - 1))
            .map(|s| (s.x, s.y, s.depth));
        assert_eq!(last, Some((x, y, 33)));
        let _ = std::fs::remove_file(&out);
    }

    /// r70: a level that would flood a building is refused and changes nothing.
    #[test]
    fn a_level_that_would_flood_a_building_is_refused() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: Greyfell absent");
            return;
        };
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        editor.refresh_water();
        let Some(map) = editor.map.as_ref() else {
            return;
        };
        let anchors = Anchors::from_map(map);
        let side = map.side();
        // The refusal is the pure rule over this map's water: raise each body very high and see
        // whether the rule names a building; the editor must then leave the depth alone.
        for index in 0..editor.water_bodies.len() {
            let blockers =
                protect::depth_blockers(map.water(), index, 60_000, side, map.heights(), &anchors);
            if blockers.is_empty() {
                continue;
            }
            let before = editor.water_bodies[index].depth;
            editor.set_water_depth(index, 60_000);
            let after = editor.map.as_ref().and_then(|m| m.water().source(index));
            assert_eq!(after.map(|s| s.depth), Some(before), "refused, unchanged");
            assert!(editor
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("Not changed")));
            return;
        }
        eprintln!("no Greyfell body floods a building at any level; rule covered by protect tests");
    }

    /// The ground search matches a name, a ground row or a tile id, and nothing else.
    #[test]
    fn the_ground_search_matches_names_rows_and_tile_ids() {
        let pick = Pickable {
            ground: Ground::Landscape(25),
            tile: 7,
        };
        assert!(ground_matches("Grass, dark", pick, ""));
        assert!(ground_matches("Grass, dark", pick, "grass"));
        assert!(ground_matches("Grass, dark", pick, "7"));
        assert!(ground_matches("Grass, dark", pick, "25"));
        assert!(!ground_matches("Grass, dark", pick, "sand"));
        assert!(!ground_matches("Grass, dark", pick, "99"));
    }

    /// The textured view's picker is the catalogue's icon grid: the count line and the search
    /// field draw, and a search that matches no ground says so (corpus-skipped).
    #[test]
    fn the_ground_grid_draws_and_says_when_the_search_matches_nothing() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let mut editor = TerrainEditor::new();
        editor.open(&path).expect("Greyfell opens");
        editor.tool = Tool::Paint;
        editor.tool_released = false;
        assert!(
            editor
                .tile_names
                .as_ref()
                .is_some_and(|names| !names.pickable().is_empty()),
            "Greyfell names paintable grounds"
        );
        let context = egui::Context::default();
        let input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(520.0, 900.0),
            )),
            ..egui::RawInput::default()
        };
        let text_of = |output: &egui::FullOutput| -> Vec<String> {
            output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_string()),
                    _ => None,
                })
                .collect()
        };
        let mut output = context.run_ui(input(), |ui| {
            crate::terrain::panels::tool_options(ui, &mut editor);
        });
        let text = text_of(&output);
        output.textures_delta.clear();
        assert!(
            text.iter()
                .any(|line| line.contains("ground") && !line.contains("ground(s)")),
            "{text:?}"
        );
        // The one search field's hint stands in for the old "Search" label (EDAUD-13).
        assert!(
            text.iter()
                .any(|line| line == "Name, ground row or tile id"),
            "{text:?}"
        );
        // Five grounds in, the grid is still the same panel: a search with no match names it.
        editor.ground_search = "zzzz-not-a-ground".to_string();
        let mut output = context.run_ui(input(), |ui| {
            crate::terrain::panels::tool_options(ui, &mut editor);
        });
        let text = text_of(&output);
        output.textures_delta.clear();
        assert!(
            text.iter()
                .any(|line| line.starts_with("No ground matches")),
            "{text:?}"
        );
        assert!(
            text.iter()
                .any(|line| line == "0 of" || line.starts_with("0 of ")),
            "{text:?}"
        );
    }

    #[test]
    fn the_three_views_draw_headless() {
        let path = greyfell();
        for with_map in [false, true] {
            let mut editor = TerrainEditor::new();
            if with_map {
                match &path {
                    Some(path) => {
                        editor.open(path).expect("Greyfell opens");
                    }
                    None => continue,
                }
            }
            let context = egui::Context::default();
            let input = || egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1600.0, 900.0),
                )),
                ..egui::RawInput::default()
            };
            let mut viewport_rect = None;
            let mut output = context.run_ui(input(), |ui| {
                let response = viewport(ui, &mut editor);
                viewport_rect = Some(response.rect);
            });
            output.textures_delta.clear();
            assert!(
                viewport_rect.is_some_and(|r| r.width() > 0.0 && r.height() > 0.0),
                "the viewport allocates the space the shell gives it"
            );
            let mut painted = 0usize;
            let mut output = context.run_ui(input(), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    crate::terrain::panels::tool_options(ui, &mut editor);
                    painted += 1;
                });
            });
            output.textures_delta.clear();
            assert_eq!(painted, 1);
            let mut output = context.run_ui(input(), |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 200.0));
                let _ = minimap_in(ui, rect, &mut editor);
            });
            output.textures_delta.clear();
        }
    }
}
