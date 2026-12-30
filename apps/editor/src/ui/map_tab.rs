// SPDX-License-Identifier: GPL-3.0-or-later
//! The Map tab's regions (UX-15): the toolbar, the palette pane, the 3-D view with its floating
//! tool strip and minimap, and the contextual inspector.
//!
//! # The layout the plan asks for
//!
//! ```text
//!  ┌ toolbar: Maps › map name · Textured|Tiles · Regenerate minimap · Lint chip ──────────────┐
//!  │ Palette (left)          │ 3-D view                         │ Inspector (right)           │
//!  │ tabs Buildings/Units/…  │  [tool strip]     [minimap]      │ tool: Sculpt/Paint/Water/…  │
//!  │ ★ favourites            │                                  │ placement: overlap, …       │
//!  │ recently used           │  [status chip]   [overlay toggles]│ selection: the record       │
//!  │ the icon grid           │                                  │ map: view, climate, lint, … │
//!  └─────────────────────────┴──────────────────────────────────┴─────────────────────────────┘
//! ```
//!
//! * The **tool strip** is one column of icon buttons over the view (Select, Sculpt, Paint, Water,
//!   Measure, Place, Start points, Portals, with their single keys):
//!   [`crate::terrain::tool_strip`] draws it and answers the click, [`crate::app`] carries it out
//!   through [`crate::terrain::tool_strip::pick`].
//! * The **inspector** is contextual: the active tool's settings first, then the placement toggles,
//!   the selected element's own details, and the map-wide settings folded under them. Nothing here
//!   starts folded, so Sculpt/Paint/Water are always visible (the plan's "Map painting starts
//!   folded" is gone).
//! * The **minimap floats** in the view's corner (a click moves the camera) and so do the overlay
//!   toggles: tile colours, passability, the lint marks and the blocking footprint.
//! * **Lint runs live**: the map's edits feed the Problems dock ([`crate::ui::problems`]) and the
//!   toolbar's chip says whether the findings are current.
//!
//! # Input
//!
//! egui's widgets draw above the blitted scene, but the placement input reads the raw pointer, so a
//! press that lands on the floating controls must not also place a record: the areas are known
//! before the frame's widgets ([`overlay_areas`]) and [`pointer_in_controls`] answers that
//! question from the previous frame's layout.
//!
//! The placement input runs **before** the terrain viewport (with the primary press taken out of
//! the frame), so the brush never paints under a placed unit: [`consume_primary_press`].

use crate::catalog::{CatalogState, Kind, PlacedSet};
use crate::dbedit::DataState;
use crate::place::{self, Family, PlaceState, Selection};
use crate::terrain::brush::BrushKind;
use crate::terrain::map::OpenMap;
use crate::terrain::panels;
use crate::terrain::tool_strip::{self, MapTool};
use crate::terrain::ui::{self as terrain_ui, TerrainEditor, ViewMode};
use crate::ui::icons::Icon;
use crate::ui::scene_life::SceneLife;
use crate::ui::style;
use crate::ui::tile_watch::TileWatch;
use crate::ui::widgets;

/// What the Map tab keeps between frames besides the terrain editor and the placement records.
#[derive(Default)]
pub struct MapTab {
    /// The tile layer as of the last frame, so a paint stroke's cells are known.
    pub tiles: TileWatch,
    /// Whether the scene is kept across tab switches, and how often it was built.
    pub life: SceneLife,
    /// How long the ground took to follow the last tile paint, milliseconds.
    pub paint_ms: Option<f64>,
    /// How many cells the last tile paint changed.
    pub paint_cells: usize,
    /// When the last tile stroke was noticed: the shell times the ground's rebuild from here.
    pub paint_started: Option<std::time::Instant>,
    /// Whether the last tile stroke also changed a quad (a cell left or entered the void).
    pub quads_changed: bool,
    /// Where the floating controls sat in the last frame: the raw placement input reads it, so a
    /// press on the strip, the minimap or an overlay button never places a record.
    pub areas: Option<OverlayAreas>,
}

impl MapTab {
    pub fn new() -> Self {
        Self::default()
    }

    /// A new map is watched from its own tiles (and the scene is somebody else's now).
    pub fn opened(&mut self, side: u16, tiles: &[u8]) {
        self.tiles.reset(side, tiles);
        self.life = SceneLife::new();
        self.paint_ms = None;
        self.paint_cells = 0;
        self.paint_started = None;
        self.quads_changed = false;
        self.areas = None;
    }

    /// The status line's sentence about the last paint's ground update, when there was one.
    pub fn paint_line(&self) -> Option<String> {
        let ms = self.paint_ms?;
        Some(format!(
            "{} ground cell{} painted, the ground followed in {ms:.0} ms",
            self.paint_cells,
            crate::ui::widgets::plural_suffix(self.paint_cells)
        ))
    }
}

/// The data table a placement family shows, when it has one: monuments and portals are records
/// of their own chunk with no row in the objects table, and a start point names a text id, not a
/// row.
pub fn data_kind(family: Family) -> Option<Kind> {
    match family {
        Family::Building => Some(Kind::Buildings),
        Family::Unit => Some(Kind::Units),
        Family::Object => Some(Kind::Objects),
        Family::Monument | Family::Portal | Family::StartPoint => None,
    }
}

/// The placements the map's records hold, as the "placed on this map" filters take them (the Data
/// tab's and the palette's): buildings including the start buildings, units and objects, by
/// catalogue kind and row. Items and spells are never placed and answer nothing.
pub fn placed_set(place: &PlaceState) -> PlacedSet {
    let mut set = PlacedSet::default();
    for (family, kind) in [
        (Family::Building, Kind::Buildings),
        (Family::Unit, Kind::Units),
        (Family::Object, Kind::Objects),
    ] {
        for id in place.placed_ids(family) {
            set.insert(kind, id);
        }
    }
    set
}

/// Whether the placement tool owns the pointer this frame: while a type is held for placing,
/// while a record is selected (a click then selects or drags it, never paints the ground), and
/// whenever the ground tools are released (Select is the active tool). `painting` is whether a
/// ground tool owns the click: `!TerrainEditor::tool_released`. `e-place`'s `handle_input`
/// documents the same rule.
pub fn place_takes_pointer(place: &PlaceState, painting: bool) -> bool {
    place.loaded() && (place.held.is_some() || place.selection != Selection::None || !painting)
}

/// Take this frame's primary-button press out of egui's input, so the terrain viewport drawn
/// after the placement input does not act on the same click (the brush would paint under the
/// placed unit). The button's held state and every other button stay as they are, so the camera's
/// middle and right drags, the wheel and the hover still work.
pub fn consume_primary_press(ctx: &egui::Context) {
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                }
            )
        });
    });
}

/// The centre of the Map tab: e-mapview's 3-D view.
pub fn viewport(ui: &mut egui::Ui, terrain: &mut TerrainEditor) -> terrain_ui::ViewportResponse {
    terrain_ui::viewport(ui, terrain)
}

/// The cell the camera jumps to for a minimap click at `cell` (fractional cells): rounded and
/// kept inside the `side` x `side` map.
pub fn minimap_target(cell: [f32; 2], side: u16) -> (u16, u16) {
    let round = |v: f32| -> u16 {
        if v.is_finite() {
            v.round().clamp(0.0, f32::from(side.saturating_sub(1))) as u16
        } else {
            0
        }
    };
    (
        round(cell.first().copied().unwrap_or(0.0)),
        round(cell.get(1).copied().unwrap_or(0.0)),
    )
}

// ---------------------------------------------------------------------------------------------
// The toolbar above the view
// ---------------------------------------------------------------------------------------------

/// What the toolbar asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ToolbarResponse {
    /// The map was changed by a button (the regenerate-minimap button).
    pub edited: bool,
    /// The map's lint was run again.
    pub linted: bool,
}

/// The Map tab's top row: the map's name, the view switch, the minimap button and the lint chip.
pub fn toolbar(ui: &mut egui::Ui, terrain: &mut TerrainEditor) -> ToolbarResponse {
    let mut out = ToolbarResponse::default();
    let theme = style::EMBER_FORGE;
    egui::Frame::NONE
        .fill(theme.bg1)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = style::SPACE_2;
                let icon = Icon::Map.rich(style::ICON, style::EMBER_FORGE.dim);
                ui.label(icon);
                ui.label(
                    egui::RichText::new("Maps")
                        .small()
                        .color(style::EMBER_FORGE.mute),
                );
                ui.label(
                    Icon::ChevronRight
                        .rich(style::ICON_SMALL, style::EMBER_FORGE.mute)
                        .small()
                        .color(style::EMBER_FORGE.mute),
                );
                let name = terrain
                    .map
                    .as_ref()
                    .map(|map| map.name().to_string())
                    .unwrap_or_else(|| "no map open".to_string());
                ui.label(egui::RichText::new(name).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // The lint chip: what the live lint says, and a click to run it again.
                    let (text, tone) = panels::lint_chip_text(terrain);
                    let (_, colour) = widgets::badge_colors(tone, style::EMBER_FORGE);
                    if ui
                .add(egui::Button::new(
                    egui::RichText::new(text).small().color(colour),
                ))
                .on_hover_text(
                    "The map lint (unreachable ground, placements on blocked cells, water the game \
                     drops, heights out of range). It runs live as the map changes; the findings \
                     are in the dock's Problems tab. A click runs it again now.",
                )
                .clicked()
            {
                terrain.run_lint();
                out.linted = true;
            }
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new("Regenerate minimap").small(),
                        ))
                        .on_hover_text(
                            "Rebuild the map's overview picture from the tiles and the ground \
                     colours; a save writes it only after this button",
                        )
                        .clicked()
                    {
                        terrain.regenerate_minimap();
                        out.edited = true;
                    }
                    let show_tiles = terrain.show_tiles();
                    if ui
                        .selectable_label(show_tiles, "Tiles")
                        .on_hover_text("Each cell's tile type as a flat colour, with the legend")
                        .clicked()
                    {
                        terrain.set_show_tiles(true);
                    }
                    if ui
                        .selectable_label(!show_tiles, "Textured")
                        .on_hover_text("The map as the game draws it")
                        .clicked()
                    {
                        terrain.set_show_tiles(false);
                    }
                });
            });
        });
    out
}

// ---------------------------------------------------------------------------------------------
// The palette pane (left)
// ---------------------------------------------------------------------------------------------

/// The left pane: the palette's header and the placement palettes ([`place::palette::pane`]).
/// Returns whether the frame changed the held type (the palette never edits the map itself).
pub fn palette_pane(
    ui: &mut egui::Ui,
    place_state: &mut PlaceState,
    catalog: &mut CatalogState,
    map: Option<&OpenMap>,
) -> bool {
    widgets::pane_header(
        ui,
        Some(Icon::Home),
        "Palette",
        Some("drag into the view, or click and click"),
    );
    let Some(map) = map else {
        ui.label(
            egui::RichText::new("Open a map to place its buildings, units and objects")
                .small()
                .weak(),
        );
        return false;
    };
    place::palette::pane(ui, place_state, catalog, map)
}

// ---------------------------------------------------------------------------------------------
// The inspector (right)
// ---------------------------------------------------------------------------------------------

/// What the inspector did this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InspectorResponse {
    /// The selected record or its type's table row was edited (the shell notes the History step).
    pub edited: bool,
}

/// The right pane: the contextual inspector. The active tool's settings first (no fold), then the
/// placement toggles, the selected element and the map-wide settings.
pub fn inspector(
    ui: &mut egui::Ui,
    terrain: &mut TerrainEditor,
    place_state: &mut PlaceState,
    data: &mut DataState,
) -> InspectorResponse {
    let active = tool_strip::active(terrain, place_state);
    widgets::pane_header(ui, Some(Icon::Info), "Inspector", Some(active.label()));
    let mut edited = false;
    egui::ScrollArea::vertical()
        .id_salt("map-inspector")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let title = match (terrain.tool_released, active.terrain()) {
                (false, Some(tool)) => tool.label(),
                _ => active.label(),
            };
            style::slot_title(ui, &format!("Tool: {title} ({})", active.key_name()));
            ui.add(
                egui::Label::new(
                    egui::RichText::new(active.detail())
                        .small()
                        .color(style::EMBER_FORGE.mute),
                )
                .wrap(),
            );
            if active == MapTool::StartPoints {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut place_state.new_start_name)
                            .hint_text("the name in the start menu")
                            .desired_width(160.0),
                    )
                    .on_hover_text(
                        "A start point's name is a text row's id: a name the game data has no \
                         row for is created in the mod's data/2016.json",
                    );
                });
            }
            edited |= panels::tool_options(ui, terrain);
            ui.add_space(4.0);
            ui.separator();
            style::slot_title(ui, "Placement");
            placement_options(ui, place_state);
            ui.add_space(4.0);
            ui.separator();
            style::slot_title(ui, "Selection");
            edited |= selection(ui, terrain, place_state, data);
            ui.add_space(4.0);
            ui.separator();
            if let Some(edited_map) =
                crate::ui::bars::category(ui, "map-settings", "Map", true, |ui| {
                    panels::map_settings(ui, terrain)
                })
            {
                edited |= edited_map;
            }
        });
    InspectorResponse { edited }
}

/// The placement toggles and the pointer's mode: the one paragraph a map maker needs.
fn placement_options(ui: &mut egui::Ui, place_state: &mut PlaceState) {
    // With nothing held, what a click does is the Select tool's text above.
    if let Some(held) = place_state.held.as_ref() {
        let mode = format!("Placing {} · click the map", held.name);
        ui.add(egui::Label::new(egui::RichText::new(mode).small().strong()).wrap());
    }
    if place_state.held.is_some() {
        match &place_state.verdict {
            crate::place::model::valid::Verdict::Invalid(why) => {
                ui.colored_label(
                    style::EMBER_FORGE.error,
                    format!("Cannot place here: {why}"),
                );
            }
            crate::place::model::valid::Verdict::Warn(why) => {
                ui.colored_label(style::EMBER_FORGE.warn, format!("Note: {why}"));
            }
            crate::place::model::valid::Verdict::Ok => {}
        }
    }
    ui.checkbox(&mut place_state.allow_overlap, "Allow overlap")
        .on_hover_text(
            "Off: a building may not overlap another building or stand on a unit. On: it may, so \
             pieces can run into each other to make a new shape. Objects on neighbouring cells \
             always overlap freely; the game keeps one object per cell, so a second on the same \
             cell is never placed.",
        );
    ui.checkbox(&mut place_state.show_blocking, "Show blocking footprint")
        .on_hover_text(
            "Tints the ground the placements around the cursor or the selection block, as the game \
             merges them: amber is blocked by one piece, red by two or more. Arrows nudge one \
             cell, [ and ] turn 15° (Shift: 1°).",
        );
    let selected = place_state.selected().len();
    if place_state.held.is_none() && selected > 1 {
        ui.label(
            egui::RichText::new(format!("{selected} elements selected · edits apply to all"))
                .small(),
        );
    }
}

/// The selected element: the instance's own details (e-place) and the type's table row (e-data).
fn selection(
    ui: &mut egui::Ui,
    terrain: &mut TerrainEditor,
    place_state: &mut PlaceState,
    data: &mut DataState,
) -> bool {
    let mut edited = false;
    if let Some(report) = terrain.scene_report.as_ref() {
        ui.label(
            egui::RichText::new(format!(
                "{}² cells · {} ground{} · {} water cell{} · {} object{} drawn",
                report.side,
                report.grounds,
                crate::ui::widgets::plural_suffix(report.grounds),
                report.water_cells,
                crate::ui::widgets::plural_suffix(report.water_cells),
                report.objects,
                crate::ui::widgets::plural_suffix(report.objects)
            ))
            .small()
            .weak(),
        );
    }
    let Some(map) = terrain.map.as_mut() else {
        ui.label(
            egui::RichText::new("Open a map to select its buildings, units and objects.")
                .small()
                .weak(),
        );
        return false;
    };
    edited |= place::details(ui, place_state, map, data.dbedit.doc.as_mut());
    // The selected record's type: the row the data tables carry for it (a unit with its own
    // stats shows its base type's row: the global values).
    let selection = place_state.selection;
    let typed = selection.family().and_then(data_kind).zip(
        place_state
            .kind_of(map, selection)
            .map(|id| match selection {
                Selection::Unit(_) => place_state.display_unit(id),
                _ => id,
            })
            .map(i64::from),
    );
    if let Some((kind, id)) = typed {
        egui::CollapsingHeader::new(format!("{} {} — its type's row", kind.singular(), id))
            .id_salt(("selection-details", kind.singular()))
            .default_open(false)
            .show(ui, |ui| {
                edited |= crate::dbedit::entity_details(ui, &mut data.dbedit, kind, id);
            });
    }
    // A selected record keeps the terrain brush off the pointer; this gives the pointer back.
    if selection != Selection::None && ui.button("Clear the selection").clicked() {
        place_state.selection = Selection::None;
        place_state.held = None;
    }
    edited
}

// ---------------------------------------------------------------------------------------------
// The floating controls over the view
// ---------------------------------------------------------------------------------------------

/// Where the floating controls sit, in the view's rectangle (points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayAreas {
    /// The tool strip's column, top-left.
    pub strip: egui::Rect,
    /// The minimap picture, top-right.
    pub minimap: egui::Rect,
    /// The overlay toggles, under the minimap.
    pub toggles: egui::Rect,
    /// The placement status chip, bottom-left.
    pub status: egui::Rect,
}

/// The margin between the view's edges and the floating controls, points.
pub const OVERLAY_MARGIN: f32 = 10.0;
/// The floating minimap's side, points.
pub const FLOATING_MINIMAP: f32 = 168.0;
/// How many overlay toggles sit in the row (tiles, passability, lint, blocking).
pub const TOGGLE_COUNT: usize = 4;

/// The floating controls' rectangles inside a view of `rect`.
pub fn overlay_areas(rect: egui::Rect) -> OverlayAreas {
    let margin = OVERLAY_MARGIN;
    let strip_width = tool_strip::WIDTH;
    let strip = egui::Rect::from_min_size(
        rect.min + egui::vec2(margin, margin),
        egui::vec2(strip_width, tool_strip::height() + 6.0),
    );
    let minimap = egui::Rect::from_min_size(
        egui::pos2(rect.max.x - margin - FLOATING_MINIMAP, rect.min.y + margin),
        egui::vec2(FLOATING_MINIMAP, FLOATING_MINIMAP),
    );
    let toggles = egui::Rect::from_min_size(
        egui::pos2(minimap.max.x - toggle_row_width(), minimap.max.y + 4.0),
        egui::vec2(toggle_row_width(), TOGGLE_SIZE.y + TOGGLE_FRAME),
    );
    let status = egui::Rect::from_min_size(
        egui::pos2(
            rect.min.x + strip_width + 2.0 * margin,
            rect.max.y - margin - 26.0,
        ),
        egui::vec2((rect.width() * 0.5).max(240.0), 26.0),
    );
    OverlayAreas {
        strip,
        minimap,
        toggles,
        status,
    }
}

/// One overlay toggle button, points.
pub const TOGGLE_SIZE: egui::Vec2 = egui::vec2(26.0, 22.0);
/// The gap between two toggle buttons.
const TOGGLE_GAP: f32 = 2.0;
/// What the row's frame adds to its buttons: the inner margin and the stroke on both sides.
const TOGGLE_FRAME: f32 = 6.0;

/// The whole toggle row's width with its frame.
fn toggle_row_width() -> f32 {
    TOGGLE_COUNT as f32 * TOGGLE_SIZE.x
        + (TOGGLE_COUNT.saturating_sub(1)) as f32 * TOGGLE_GAP
        + TOGGLE_FRAME
}

/// Draw the overlay toggle row with its right edge on the minimap's, and report the clicked
/// button. The buttons have one fixed size: egui's own button padding made them wider than the
/// area's arithmetic and the row ran past the view's right edge into the inspector.
fn toggle_row<T: Copy>(
    ui: &mut egui::Ui,
    areas: &OverlayAreas,
    toggles: &[(Icon, &str, bool, T)],
) -> (Option<T>, egui::Rect) {
    let theme = style::EMBER_FORGE;
    let mut clicked = None;
    let shown = egui::Area::new(egui::Id::NULL.with("map-overlay-toggles"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(egui::pos2(areas.minimap.max.x, areas.toggles.min.y))
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(theme.scrim)
                .stroke(egui::Stroke::new(1.0, theme.line_strong))
                .corner_radius(egui::CornerRadius::same(style::RADIUS_ROW))
                .inner_margin(egui::Margin::same(2))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(TOGGLE_GAP, 0.0);
                        ui.spacing_mut().button_padding = egui::Vec2::ZERO;
                        ui.spacing_mut().interact_size = TOGGLE_SIZE;
                        for (icon, hint, on, toggle) in toggles {
                            let colour = if *on { theme.accent } else { theme.dim };
                            let button = egui::Button::new(icon.rich(style::ICON, colour))
                                .fill(if *on { theme.accent_bg } else { theme.scrim });
                            if ui
                                .add_sized(TOGGLE_SIZE, button)
                                .on_hover_text(*hint)
                                .clicked()
                            {
                                clicked = Some(*toggle);
                            }
                        }
                    });
                });
        });
    (clicked, shown.response.rect)
}

/// Whether a window point is over one of the floating controls: the raw placement input must not
/// act on such a press (egui's widgets draw above the map but do not consume the raw event).
pub fn pointer_in_controls(areas: &OverlayAreas, pos: egui::Pos2) -> bool {
    areas.strip.contains(pos)
        || areas.minimap.contains(pos)
        || areas.toggles.contains(pos)
        || areas.status.contains(pos)
}

/// What the floating controls asked for this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OverlayResponse {
    /// The tool the strip's click picked.
    pub picked_tool: Option<MapTool>,
    /// The camera jumped (a minimap click).
    pub camera_moved: bool,
}

/// Draw the floating controls over a view of `rect`: the tool strip, the minimap, the overlay
/// toggles and the status chip. None of them edits the map; the caller carries the tool pick out
/// ([`tool_strip::pick`]) and applies the minimap jump here, because it only moves the camera.
pub fn overlays(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    terrain: &mut TerrainEditor,
    place_state: &mut PlaceState,
) -> OverlayResponse {
    let areas = overlay_areas(rect);
    let mut out = OverlayResponse::default();
    if terrain.map.is_none() {
        return out;
    }
    out.picked_tool = tool_strip::strip(
        ui,
        areas.strip.min,
        tool_strip::active(terrain, place_state),
    );
    // The minimap: the picture, the camera's footprint and a click that moves the camera.
    let theme = style::EMBER_FORGE;
    egui::Area::new(egui::Id::NULL.with("map-floating-minimap"))
        .order(egui::Order::Foreground)
        .fixed_pos(areas.minimap.min)
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(theme.scrim)
                .stroke(egui::Stroke::new(1.0, theme.line_strong))
                .corner_radius(egui::CornerRadius::same(style::RADIUS_ROW))
                .inner_margin(egui::Margin::same(3))
                .show(ui, |ui| {
                    let side = areas.minimap.width() - 6.0;
                    let (picture, _) =
                        ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
                    if let Some(cell) = terrain_ui::minimap_in(ui, picture, terrain) {
                        let map_side = terrain.map.as_ref().map_or(0, OpenMap::side);
                        let (x, y) = minimap_target(cell, map_side);
                        terrain.look_at(x, y);
                        out.camera_moved = true;
                    }
                });
        });
    // The overlay toggles: tiles, passability, the lint marks and the blocking footprint.
    let toggles = [
        (
            Icon::Grid,
            "Tile colours (the Tiles view)",
            terrain.show_tiles(),
            Toggle::Tiles,
        ),
        (
            Icon::Shield,
            "Passability overlay",
            terrain.overlay == terrain_ui::OverlayMode::Passability,
            Toggle::Passability,
        ),
        (
            Icon::Alert,
            "Lint marks: the findings' cells on the ground",
            terrain.show_lint,
            Toggle::Lint,
        ),
        (
            Icon::Layers,
            "Blocking footprint of the placements",
            place_state.show_blocking,
            Toggle::Blocking,
        ),
    ];
    let (clicked, _) = toggle_row(ui, &areas, &toggles);
    if let Some(toggle) = clicked {
        match toggle {
            Toggle::Tiles => {
                let show = !terrain.show_tiles();
                terrain.set_show_tiles(show);
            }
            Toggle::Passability => {
                // The shell rebuilds the scene from `take_wanted`; the panel's own button does the
                // same, so the two can never disagree.
                let next = if terrain.overlay == terrain_ui::OverlayMode::Passability {
                    terrain_ui::OverlayMode::None
                } else {
                    terrain_ui::OverlayMode::Passability
                };
                terrain.set_overlay(next);
            }
            Toggle::Lint => {
                terrain.show_lint = !terrain.show_lint;
                if terrain.show_lint && terrain.lint.is_none() {
                    terrain.run_lint();
                }
            }
            Toggle::Blocking => {
                place_state.show_blocking = !place_state.show_blocking;
            }
        }
    }
    // The status chip: what the click does, the hovered cell and the measure line.
    let chip = status_line(terrain, place_state);
    egui::Area::new(egui::Id::NULL.with("map-status-chip"))
        .order(egui::Order::Foreground)
        .fixed_pos(areas.status.min)
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(theme.scrim)
                .stroke(egui::Stroke::new(1.0, theme.line_strong))
                .corner_radius(egui::CornerRadius::same(style::RADIUS_ROW))
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = style::SPACE_2;
                        ui.label(egui::RichText::new(chip).small().color(theme.text));
                    });
                });
        });
    // The lint marks over the ground, in the same foreground layer as the controls.
    if terrain.show_lint {
        draw_lint_marks(ui, rect, terrain);
    }
    out
}

/// The project's named map markers over the view (EDAUD-49): a ring of the marker's reach around
/// its cell and its name above it, drawn like the measure tool's line — egui shapes over the
/// viewport, gone with the frame, so a marker never becomes map data. Only the open map's own
/// markers draw: a marker names its map by the campaign's platform row (`Campaign\001_liannon`).
pub fn draw_markers(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    terrain: &TerrainEditor,
    markers: &[crate::project::MapMarker],
    source: Option<&std::path::Path>,
) -> usize {
    let Some(open) = source else {
        return 0;
    };
    let open = open
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let theme = style::EMBER_FORGE;
    let painter = ui.painter_at(rect);
    let mut drawn = 0;
    for marker in markers {
        let named = marker.map.replace('\\', "/").to_ascii_lowercase();
        if !open.ends_with(&format!("{named}.map")) {
            continue;
        }
        let Some(at) = terrain_ui::cell_screen(terrain, marker.cell, rect) else {
            continue;
        };
        // One cell's points on the ground at the marker's depth, from a neighbour cell on the
        // same row; a fixed small ring when the neighbour is off the view (a close camera).
        let cell_px = terrain_ui::cell_screen(
            terrain,
            (marker.cell.0.saturating_add(1), marker.cell.1),
            rect,
        )
        .map(|next| next.distance(at))
        .filter(|px| *px > 1.0)
        .unwrap_or(8.0);
        let reach = f32::from(marker.radius) * cell_px;
        painter.circle_stroke(at, reach.max(6.0), egui::Stroke::new(2.0, theme.accent));
        painter.circle_filled(at, 3.0, theme.accent);
        let galley = painter.layout_no_wrap(
            marker.name.clone(),
            egui::FontId::proportional(12.0),
            theme.text,
        );
        let box_rect = egui::Rect::from_min_size(
            at - egui::vec2(galley.size().x / 2.0, reach.max(6.0) + 18.0),
            galley.size(),
        )
        .expand(4.0);
        painter.rect_filled(box_rect, 4.0, theme.scrim);
        painter.rect_stroke(
            box_rect,
            4.0,
            egui::Stroke::new(1.0, theme.line_strong),
            egui::StrokeKind::Inside,
        );
        painter.galley(box_rect.min + egui::vec2(4.0, 4.0), galley, theme.text);
        drawn += 1;
    }
    drawn
}

/// The one line the status chip shows: the active tool, the cell under the pointer and, while the
/// measure tool is on, the measured distance.
fn status_line(terrain: &TerrainEditor, place_state: &PlaceState) -> String {
    let active = tool_strip::active(terrain, place_state);
    let mut line = match place_state.held.as_ref() {
        Some(held) => format!("Placing: {}", held.name),
        // What the click does; the tool's name and key are in the strip and the inspector.
        None => format!(
            "{} — {}",
            active.label(),
            active.detail().split('\n').next().unwrap_or("")
        ),
    };
    if let Some((x, y)) = terrain.hover {
        let height = terrain
            .map
            .as_ref()
            .and_then(|m| m.height(x, y))
            .unwrap_or(0);
        line.push_str(&format!(" · cell {x}, {y} · height {height}"));
    }
    if active == MapTool::Measure {
        if let Some(measure) = terrain.measure_line() {
            line.push_str(&format!(" · {measure}"));
        }
    }
    line
}

/// One overlay button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Toggle {
    Tiles,
    Passability,
    Lint,
    Blocking,
}

/// The lint's findings as amber diamonds on the ground, over the view (UX-15).
fn draw_lint_marks(ui: &egui::Ui, rect: egui::Rect, terrain: &TerrainEditor) {
    let Some(report) = terrain.lint.as_ref() else {
        return;
    };
    let theme = style::EMBER_FORGE;
    let painter = ui.painter_at(rect);
    for issue in report.issues.iter().take(128) {
        let Some(point) = terrain_ui::cell_screen(terrain, issue.cell, rect) else {
            continue;
        };
        let r = 5.0;
        let diamond = vec![
            point + egui::vec2(0.0, -r),
            point + egui::vec2(r, 0.0),
            point + egui::vec2(0.0, r),
            point + egui::vec2(-r, 0.0),
        ];
        painter.add(egui::Shape::convex_polygon(
            diamond,
            theme.warn.gamma_multiply(0.45),
            egui::Stroke::new(1.0, theme.warn),
        ));
    }
    painter.text(
        rect.left_bottom() + egui::vec2(OVERLAY_MARGIN, -OVERLAY_MARGIN - 18.0),
        egui::Align2::LEFT_BOTTOM,
        format!(
            "{} lint mark{}",
            report.issues.len().min(128),
            crate::ui::widgets::plural_suffix(report.issues.len().min(128))
        ),
        egui::FontId::proportional(11.0),
        theme.warn,
    );
}

// ---------------------------------------------------------------------------------------------
// The map's single-key tools
// ---------------------------------------------------------------------------------------------

/// The map's own keys (V, 1, 2, 3, B, S, P, M): pick a tool. They are not in the global registry
/// because a global chord needs Ctrl or Alt (typing must stay possible); the Map tab reads them
/// itself while it shows. A key with Ctrl or Alt is somebody else's and is left alone. Returns the
/// last tool it picked.
pub fn keys(
    ctx: &egui::Context,
    terrain: &mut TerrainEditor,
    place_state: &mut PlaceState,
) -> Option<MapTool> {
    if ctx.egui_wants_keyboard_input() {
        return None;
    }
    let pressed: Vec<egui::Key> = ctx.input(|input| {
        input
            .events
            .iter()
            .filter_map(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.ctrl && !modifiers.alt && !modifiers.command => Some(*key),
                _ => None,
            })
            .collect()
    });
    let mut picked = None;
    for key in pressed {
        if let Some(tool) = MapTool::from_key(key) {
            tool_strip::pick(tool, terrain, place_state);
            picked = Some(tool);
        }
    }
    picked
}

/// The sculpt brush chords: Alt with a digit. The digits alone are the tool strip's
/// ([`keys`]: 1 Sculpt, 2 Paint, 3 Water).
pub const BRUSH_KEYS: [(egui::Key, BrushKind); 4] = [
    (egui::Key::Num1, BrushKind::Raise),
    (egui::Key::Num2, BrushKind::Lower),
    (egui::Key::Num3, BrushKind::Smooth),
    (egui::Key::Num4, BrushKind::Flatten),
];

/// What the map's view keys asked for in a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewKeys {
    /// Alt+1..4: the sculpt brush.
    pub brush: Option<BrushKind>,
    /// T: the textured view and the tile view, one for the other.
    pub toggle_view: bool,
}

impl ViewKeys {
    /// Carry the keys out on the terrain editor.
    pub fn apply(self, terrain: &mut TerrainEditor) {
        if let Some(kind) = self.brush {
            terrain.brush.kind = kind;
        }
        if self.toggle_view {
            terrain.mode = match terrain.mode {
                ViewMode::Textured => ViewMode::Tiles,
                ViewMode::Tiles => ViewMode::Textured,
            };
        }
    }
}

/// Read the brush chords and the view toggle. While a text field has the keyboard they are
/// typing, and a key with Ctrl is somebody else's.
pub fn view_keys(ctx: &egui::Context) -> ViewKeys {
    let mut out = ViewKeys::default();
    if ctx.egui_wants_keyboard_input() {
        return out;
    }
    ctx.input(|input| {
        for event in &input.events {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            if modifiers.ctrl || modifiers.command {
                continue;
            }
            if modifiers.alt {
                if let Some((_, kind)) = BRUSH_KEYS.iter().find(|(k, _)| k == key) {
                    out.brush = Some(*kind);
                }
            } else if *key == egui::Key::T {
                out.toggle_view = true;
            }
        }
    });
    out
}

/// The drag-and-drop of a palette type into the map: while the palette holds a type that came
/// from a drag, a release over the view places it (`PlaceState::drop_at`). Returns whether a
/// record was placed.
pub fn drop_dragged(ctx: &egui::Context, place_state: &mut PlaceState, map: &mut OpenMap) -> bool {
    // Only a type that came from a palette drag places on release: a held type that was clicked
    // places on the press, and the release that follows it must not place a second record.
    if !place_state.drag || place_state.held.is_none() {
        return false;
    }
    let released = ctx.input(|i| i.pointer.button_released(egui::PointerButton::Primary));
    if !released {
        return false;
    }
    let Some(cell) = place_state.hover else {
        place_state.drag = false;
        return false;
    };
    place_state.drop_at(map, cell)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::place::PlaceState;

    /// EDAUD-49: the project's markers draw over the open map — a ring of the
    /// marker's reach, a dot and the name — and a marker of another map draws
    /// nothing here.
    #[test]
    fn the_project_markers_draw_over_their_own_map() {
        let dir = std::env::temp_dir().join(format!("map-tab-markers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let map_dir = dir.join("Campaign");
        std::fs::create_dir_all(&map_dir).unwrap();
        let path = map_dir.join("001_liannon.map");
        std::fs::write(&path, crate::place::model::tests_support::sample_map()).unwrap();
        let mut terrain = TerrainEditor::new();
        terrain.open(&path).expect("the map opens");
        let markers = vec![
            crate::project::MapMarker {
                name: "The old bridge".to_string(),
                map: "Campaign\\001_liannon".to_string(),
                cell: (4, 4),
                radius: 2,
            },
            crate::project::MapMarker {
                name: "Another map's place".to_string(),
                map: "Campaign\\002_elsewhere".to_string(),
                cell: (8, 8),
                radius: 4,
            },
        ];
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let context = egui::Context::default();
        let mut drawn = 0;
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            drawn = draw_markers(ui, rect, &terrain, &markers, Some(&path));
        });
        output.textures_delta.clear();
        assert_eq!(drawn, 1, "only the open map's own marker draws");
    }

    /// A click on the minimap names the cell under it, and the camera jump is that cell rounded
    /// and kept inside the map (the minimap's click mapping).
    #[test]
    fn a_minimap_click_maps_to_the_cell_under_it() {
        use crate::terrain::ui::minimap_point_to_cell;
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 200.0));
        // The middle of a 256-cell map picture is cell 128; the corners are the map's corners.
        assert_eq!(
            minimap_point_to_cell(rect.center(), rect, 256.0),
            [128.0, 128.0]
        );
        assert_eq!(minimap_point_to_cell(rect.min, rect, 256.0), [0.0, 0.0]);
        assert_eq!(minimap_point_to_cell(rect.max, rect, 256.0), [256.0, 256.0]);
        // x runs right and y runs down the picture.
        assert_eq!(
            minimap_point_to_cell(egui::pos2(10.0 + 50.0, 20.0 + 150.0), rect, 256.0),
            [64.0, 192.0]
        );
        // A point outside is clamped to the edge.
        assert_eq!(
            minimap_point_to_cell(egui::pos2(-500.0, 9999.0), rect, 256.0),
            [0.0, 256.0]
        );
        // The jump rounds and never leaves the map (the far edge is cell side - 1).
        assert_eq!(minimap_target([64.4, 191.6], 256), (64, 192));
        assert_eq!(minimap_target([256.0, 256.0], 256), (255, 255));
        assert_eq!(minimap_target([f32::NAN, 3.0], 256), (0, 3));
    }

    #[test]
    fn the_families_name_their_table() {
        assert_eq!(data_kind(Family::Building), Some(Kind::Buildings));
        assert_eq!(data_kind(Family::Unit), Some(Kind::Units));
        assert_eq!(data_kind(Family::Object), Some(Kind::Objects));
        assert_eq!(data_kind(Family::StartPoint), None);
    }

    #[test]
    fn the_pointer_belongs_to_placement_only_while_it_is_placing_or_selected() {
        let place_state = PlaceState::new();
        assert!(
            !place_takes_pointer(&place_state, false),
            "no map, no ownership"
        );
    }

    /// The floating controls are inside the view and never overlap each other: the strip is on
    /// the left, the minimap top-right, the toggles under it and the chip bottom-left.
    #[test]
    fn the_floating_controls_sit_in_the_view_corners() {
        let rect = egui::Rect::from_min_size(egui::pos2(270.0, 80.0), egui::vec2(1000.0, 700.0));
        let areas = overlay_areas(rect);
        for area in [areas.strip, areas.minimap, areas.toggles, areas.status] {
            assert!(
                rect.contains_rect(area),
                "{area:?} escapes the view {rect:?}"
            );
        }
        assert!(areas.strip.left() < rect.center().x);
        assert!(areas.minimap.right() > rect.center().x);
        assert!(areas.toggles.top() >= areas.minimap.bottom());
        assert!(!areas.strip.intersects(areas.minimap));
        assert!(!areas.strip.intersects(areas.status));
        // A press on a control is not a placement click; the empty middle is.
        assert!(pointer_in_controls(&areas, areas.strip.center()));
        assert!(pointer_in_controls(&areas, areas.minimap.center()));
        assert!(!pointer_in_controls(&areas, rect.center()));
    }

    /// The overlay toggles' drawn row stays inside the view: its right edge is the minimap's and
    /// never past the view into the inspector (edt07's note).
    #[test]
    fn the_overlay_toggle_row_is_drawn_inside_the_view() {
        let rect = egui::Rect::from_min_size(egui::pos2(270.0, 80.0), egui::vec2(700.0, 500.0));
        let areas = overlay_areas(rect);
        let ctx = egui::Context::default();
        let mut drawn = None;
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                style::apply(ui.ctx());
                let toggles = [
                    (Icon::Grid, "a", false, 0u8),
                    (Icon::Shield, "b", false, 1),
                    (Icon::Alert, "c", true, 2),
                    (Icon::Layers, "d", false, 3),
                ];
                drawn = Some(toggle_row(ui, &areas, &toggles).1);
            });
            output.textures_delta.clear();
        }
        let drawn = drawn.expect("drawn");
        assert!(drawn.right() <= rect.right(), "{drawn:?} past {rect:?}");
        assert!(drawn.left() >= rect.left(), "{drawn:?}");
        assert!(
            (drawn.width() - areas.toggles.width()).abs() <= 1.0,
            "{drawn:?} vs {:?}",
            areas.toggles
        );
        assert!(drawn.top() >= areas.minimap.bottom(), "{drawn:?}");
    }

    /// A digit alone is the tool strip's, Alt with it is the brush's, and neither a digit nor T
    /// does anything while a text field has the keyboard.
    #[test]
    fn the_brush_keys_need_alt_and_leave_a_focused_field_alone() {
        let press = |key, modifiers| egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..egui::RawInput::default()
        };
        let read = |ctx: &egui::Context, input, field: bool| {
            let mut text = String::new();
            let mut got = ViewKeys::default();
            let mut output = ctx.run_ui(input, |ui| {
                if field {
                    ui.add(crate::ui::widgets::line_edit(&mut text))
                        .request_focus();
                }
                got = view_keys(ui.ctx());
            });
            output.textures_delta.clear();
            got
        };
        let ctx = egui::Context::default();
        let alt = read(&ctx, press(egui::Key::Num2, egui::Modifiers::ALT), false);
        assert_eq!(alt.brush, Some(BrushKind::Lower));
        let plain = read(&ctx, press(egui::Key::Num2, egui::Modifiers::NONE), false);
        assert_eq!(plain, ViewKeys::default(), "a plain digit is not a brush");
        let view = read(&ctx, press(egui::Key::T, egui::Modifiers::NONE), false);
        assert!(view.toggle_view);

        let ctx = egui::Context::default();
        // The first frame gives the field the keyboard.
        let _ = read(&ctx, egui::RawInput::default(), true);
        for (key, modifiers) in [
            (egui::Key::Num2, egui::Modifiers::ALT),
            (egui::Key::T, egui::Modifiers::NONE),
        ] {
            assert_eq!(read(&ctx, press(key, modifiers), true), ViewKeys::default());
        }

        let mut terrain = TerrainEditor::new();
        let before = terrain.mode;
        ViewKeys {
            brush: Some(BrushKind::Flatten),
            toggle_view: true,
        }
        .apply(&mut terrain);
        assert_eq!(terrain.brush.kind, BrushKind::Flatten);
        assert_ne!(terrain.mode, before);
    }

    /// The single keys pick the tools, and a key inside a text field stays typing.
    #[test]
    fn the_map_keys_pick_tools() {
        let ctx = egui::Context::default();
        let mut terrain = TerrainEditor::new();
        let mut place_state = PlaceState::new();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Num2,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..egui::RawInput::default()
        };
        let mut picked = None;
        let mut output = ctx.run_pass(input, |ctx| {
            picked = keys(ctx, &mut terrain, &mut place_state);
        });
        output.textures_delta.clear();
        assert_eq!(picked, Some(MapTool::Paint));
        assert_eq!(terrain.tool, crate::terrain::ui::Tool::Paint);
        assert!(!terrain.tool_released);
        // A second press of the same key lets it go, exactly as the strip's second click does.
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Num2,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_pass(input, |ctx| {
            let _ = keys(ctx, &mut terrain, &mut place_state);
        });
        output.textures_delta.clear();
        assert!(terrain.tool_released, "the second press released the tool");
    }

    /// The empty slots draw without a map, and the inspector always shows the tool's settings.
    #[test]
    fn the_empty_slots_draw_without_a_map() {
        let ctx = egui::Context::default();
        let mut terrain = TerrainEditor::new();
        let mut data = DataState::new();
        let mut place_state = PlaceState::new();
        let mut catalog = CatalogState::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_pass(input, |ctx| {
            style::apply(ctx);
            ctx.root_ui(|ui| {
                let _ = palette_pane(ui, &mut place_state, &mut catalog, None);
                let _ = inspector(ui, &mut terrain, &mut place_state, &mut data);
                let _ = viewport(ui, &mut terrain);
                consume_primary_press(ui.ctx());
            });
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty(), "the empty slots draw their text");
    }

    #[test]
    fn the_paint_line_says_how_fast_the_ground_followed() {
        let mut tab = MapTab::new();
        assert_eq!(tab.paint_line(), None);
        tab.paint_ms = Some(210.0);
        tab.paint_cells = 12;
        assert_eq!(
            tab.paint_line().as_deref(),
            Some("12 ground cells painted, the ground followed in 210 ms")
        );
    }

    #[test]
    fn the_primary_press_is_the_only_thing_taken() {
        let ctx = egui::Context::default();
        let press = egui::Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        let release = egui::Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        };
        let right = egui::Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        let input = egui::RawInput {
            events: vec![press, release, right],
            ..egui::RawInput::default()
        };
        let mut seen = 0;
        let mut output = ctx.run_pass(input, |ctx| {
            consume_primary_press(ctx);
            seen = ctx.input(|i| i.events.len());
        });
        output.textures_delta.clear();
        assert_eq!(
            seen, 2,
            "the press is gone; the release and the right button stay"
        );
    }
}
