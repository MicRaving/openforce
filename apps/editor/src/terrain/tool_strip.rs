// SPDX-License-Identifier: GPL-3.0-or-later
//! The Map tab's tool strip (UX-15): the tools as one column of icon buttons that floats over the
//! 3-D view, each with its single-key shortcut.
//!
//! # The tools
//!
//! The strip names what a click on the map does, in one place:
//!
//! * **Select** (`V`) — the empty hand: click a placed element, Shift+click adds, drag moves,
//!   Del deletes (EDITOR-PLACE-01). This is `TerrainEditor::tool_released`.
//! * **Sculpt** (`1`), **Paint** (`2`), **Water** (`3`) — the terrain tools, whose settings stand at
//!   the top of the inspector ([`crate::terrain::panels::tool_options`]). A second click on the
//!   active tool lets it go and Select takes over (owner, 2026-11-26).
//! * **Measure** (`M`) — click two cells and read the walk distance; it changes nothing.
//! * **Place** (`B`) — the placement tool with the palette's pick; with nothing held it opens the
//!   Buildings palette so the pick is one click away.
//! * **Start points** (`S`) and **Portals** (`P`) — the two placement records the catalogue has no
//!   row for (a start point is chunk `0x37` with a text id, a portal chunk `0x23`), so they are
//!   armed straight from the strip instead of hiding as a row inside the Buildings palette.
//!
//! # Why it lives here and not in `terrain::ui`
//!
//! The strip is one widget over the viewport, not a tool: it draws the tool state and answers the
//! click, and the Map tab ([`crate::ui::map_tab`]) carries the answer out, because only it may
//! touch both the terrain editor and the placement records.

use crate::place::{Family, Pick, PlaceState};
use crate::terrain::ui::{TerrainEditor, Tool};
use crate::ui::icons::Icon;
use crate::ui::style;

/// What a click on the map carries out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapTool {
    /// The empty hand: select, move and delete placed elements.
    Select,
    /// The height brush.
    Sculpt,
    /// The tile/ground brush.
    Paint,
    /// The water tool.
    Water,
    /// The placement tool (the palette's pick).
    Place,
    /// Place a start point (chunk `0x37`).
    StartPoints,
    /// Place a portal (chunk `0x23`).
    Portals,
    /// Measure two cells.
    Measure,
}

impl MapTool {
    /// Every tool, in the strip's order.
    pub const ALL: [MapTool; 8] = [
        MapTool::Select,
        MapTool::Sculpt,
        MapTool::Paint,
        MapTool::Water,
        MapTool::Measure,
        MapTool::Place,
        MapTool::StartPoints,
        MapTool::Portals,
    ];

    /// The tool's name (the tooltip's first word).
    pub fn label(self) -> &'static str {
        match self {
            MapTool::Select => "Select",
            MapTool::Sculpt => "Sculpt",
            MapTool::Paint => "Paint",
            MapTool::Water => "Water",
            MapTool::Place => "Place",
            MapTool::StartPoints => "Start points",
            MapTool::Portals => "Portals",
            MapTool::Measure => "Measure",
        }
    }

    /// The single key that picks it. Single keys are the map's own (they need no Ctrl, so they are
    /// not in the global shortcut registry: [`crate::ui::map_tab`] reads them while the Map tab
    /// shows).
    pub fn key(self) -> egui::Key {
        match self {
            MapTool::Select => egui::Key::V,
            MapTool::Sculpt => egui::Key::Num1,
            MapTool::Paint => egui::Key::Num2,
            MapTool::Water => egui::Key::Num3,
            MapTool::Place => egui::Key::B,
            MapTool::StartPoints => egui::Key::S,
            MapTool::Portals => egui::Key::P,
            MapTool::Measure => egui::Key::M,
        }
    }

    /// The key as the tooltip writes it.
    pub fn key_name(self) -> &'static str {
        match self {
            MapTool::Select => "V",
            MapTool::Sculpt => "1",
            MapTool::Paint => "2",
            MapTool::Water => "3",
            MapTool::Place => "B",
            MapTool::StartPoints => "S",
            MapTool::Portals => "P",
            MapTool::Measure => "M",
        }
    }

    /// The tool the key picks, if it picks one.
    pub fn from_key(key: egui::Key) -> Option<MapTool> {
        MapTool::ALL.into_iter().find(|tool| tool.key() == key)
    }

    /// The tool a scripted `strip:` step names (`select`, `sculpt`, `paint`, `water`, `measure`,
    /// `place`, `startpoints`, `portals`; the label lowercased with its spaces removed also
    /// answers).
    pub fn from_name(name: &str) -> Option<MapTool> {
        let wanted = name
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '_', '-'], "");
        MapTool::ALL.into_iter().find(|tool| {
            tool.label().to_ascii_lowercase().replace(' ', "") == wanted
                || match tool {
                    MapTool::Sculpt => wanted == "height",
                    MapTool::StartPoints => wanted == "start" || wanted == "startpoint",
                    MapTool::Portals => wanted == "portal",
                    _ => false,
                }
        })
    }

    /// The terrain tool this one is, if it is one.
    pub fn terrain(self) -> Option<Tool> {
        match self {
            MapTool::Sculpt => Some(Tool::Height),
            MapTool::Paint => Some(Tool::Paint),
            MapTool::Water => Some(Tool::Water),
            MapTool::Measure => Some(Tool::Measure),
            _ => None,
        }
    }

    /// The strip's icon.
    pub fn icon(self) -> Icon {
        match self {
            MapTool::Select => Icon::Grip,
            MapTool::Sculpt => Icon::Mountain,
            MapTool::Paint => Icon::Brush,
            MapTool::Water => Icon::Drop,
            MapTool::Place => Icon::Building,
            MapTool::StartPoints => Icon::Flag,
            MapTool::Portals => Icon::Portal,
            MapTool::Measure => Icon::Grid,
        }
    }

    /// The tooltip: the name, its key and what the click does.
    pub fn hint(self) -> String {
        format!("{} ({})\n{}", self.label(), self.key_name(), self.detail())
    }

    /// What the click does, without the tool's name.
    pub fn detail(self) -> &'static str {
        match self {
            MapTool::Select => "click a placed element, Shift+click adds, drag moves, Del deletes",
            MapTool::Sculpt => Tool::Height.hint(),
            MapTool::Paint => Tool::Paint.hint(),
            MapTool::Water => Tool::Water.hint(),
            MapTool::Place => {
                "click the map to place the type the palette holds; click the active tool again to \
                 let it go"
            }
            MapTool::StartPoints => {
                "click the map to place a start point the start menu can name; its text id is \
                 the inspector's Name field"
            }
            MapTool::Portals => {
                "click the map to place a portal record; the inspector turns it and a \
                 campaign script names it"
            }
            MapTool::Measure => Tool::Measure.hint(),
        }
    }
}

/// The tool the map currently carries out, from the terrain editor's and the placement records'
/// state. The placement side wins while a type is held, so a held start point shows as *Start
/// points* and not as the terrain tool that was active before.
pub fn active(terrain: &TerrainEditor, place: &PlaceState) -> MapTool {
    match place.held.as_ref().map(|pick| pick.family) {
        Some(Family::StartPoint) => return MapTool::StartPoints,
        Some(Family::Portal) => return MapTool::Portals,
        Some(_) => return MapTool::Place,
        None => {}
    }
    if terrain.tool_released {
        return MapTool::Select;
    }
    match terrain.tool {
        Tool::Height => MapTool::Sculpt,
        Tool::Paint => MapTool::Paint,
        Tool::Water => MapTool::Water,
        Tool::Measure => MapTool::Measure,
    }
}

/// What picking a tool did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// The frame changed the ground or the placement records (nothing today: picking a tool only
    /// selects it, but the panels report their own edits this way).
    pub edited: bool,
    /// The tool that was active let go (a second click on it, or Select).
    pub released: bool,
}

/// Carry out the strip's (or a key's) pick. A second click on the active terrain tool lets it go
/// and Select takes over (owner, 2026-11-26); picking a ground tool lets a held placement go, so
/// the same click never paints and places.
pub fn pick(tool: MapTool, terrain: &mut TerrainEditor, place: &mut PlaceState) -> Applied {
    let before = active(terrain, place);
    match tool {
        MapTool::Select => {
            terrain.tool_released = true;
            if place.held.take().is_some() {
                place.status = Some("let go: the cursor selects again".to_string());
            }
        }
        MapTool::Place => {
            terrain.tool_released = true;
            if place.held.is_none() {
                place.open_category = Some(place.open_category.unwrap_or(Family::Building));
            }
        }
        MapTool::StartPoints => {
            if before == MapTool::StartPoints {
                // A second click lets the marker go, exactly as the other tools do.
                place.held = None;
                place.status = Some("let go: the cursor selects again".to_string());
            } else {
                terrain.tool_released = true;
                let name = place.new_start_name.trim().to_string();
                place.held = Some(Pick::new(
                    Family::StartPoint,
                    0,
                    if name.is_empty() {
                        "Start point".to_string()
                    } else {
                        format!("Start point \"{name}\"")
                    },
                ));
            }
        }
        MapTool::Portals => {
            if before == MapTool::Portals {
                place.held = None;
                place.status = Some("let go: the cursor selects again".to_string());
            } else {
                terrain.tool_released = true;
                place.held = Some(Pick::new(Family::Portal, 0, "Portal"));
            }
        }
        MapTool::Sculpt | MapTool::Paint | MapTool::Water | MapTool::Measure => {
            let picked = tool.terrain().unwrap_or_default();
            let same = !terrain.tool_released && terrain.tool == picked;
            place.held = None;
            if same {
                // The second click on the active tool releases it.
                terrain.tool_released = true;
            } else {
                terrain.tool = picked;
                terrain.tool_released = false;
                if picked == Tool::Water {
                    terrain.refresh_water();
                }
            }
        }
    }
    let after = active(terrain, place);
    Applied {
        edited: false,
        released: after == MapTool::Select && before != MapTool::Select,
    }
}

/// The strip's drawn width, points (one 32-point button and the frame's padding).
pub const WIDTH: f32 = 40.0;
/// One button's side, points.
pub const BUTTON: f32 = 32.0;
/// The gap between the buttons, points.
pub const GAP: f32 = 2.0;

/// The height the strip takes for its buttons.
pub fn height() -> f32 {
    let count = MapTool::ALL.len() as f32;
    count * BUTTON + (count - 1.0) * GAP
}

/// Draw the strip at `at` in a foreground area over the viewport; returns the tool a click picked.
///
/// The caller carries the pick out ([`pick`]) — the strip mutates nothing.
pub fn strip(ui: &mut egui::Ui, at: egui::Pos2, active: MapTool) -> Option<MapTool> {
    let theme = style::theme(ui.ctx());
    let mut clicked = None;
    egui::Area::new(egui::Id::NULL.with("map-tool-strip"))
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(theme.scrim)
                .stroke(egui::Stroke::new(1.0, theme.line_strong))
                .corner_radius(egui::CornerRadius::same(style::RADIUS_ROW))
                .inner_margin(egui::Margin::same(3))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, GAP);
                    ui.vertical(|ui| {
                        for tool in MapTool::ALL {
                            let on = tool == active;
                            let colour = if on { theme.accent } else { theme.dim };
                            let button = egui::Button::new(tool.icon().rich(20.0, colour))
                                .min_size(egui::vec2(BUTTON, BUTTON))
                                .fill(if on { theme.accent_bg } else { theme.scrim })
                                .stroke(egui::Stroke::NONE);
                            let response = ui.add(button).on_hover_text(tool.hint());
                            if response.clicked() {
                                clicked = Some(tool);
                            }
                        }
                    });
                });
        });
    clicked
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// Every tool has its own key, and a key names its tool back.
    #[test]
    fn every_tool_has_one_key() {
        let mut keys: Vec<egui::Key> = MapTool::ALL.iter().map(|tool| tool.key()).collect();
        let count = keys.len();
        keys.sort_by_key(|key| format!("{key:?}"));
        keys.dedup();
        assert_eq!(keys.len(), count, "two tools share a key");
        for tool in MapTool::ALL {
            assert_eq!(MapTool::from_key(tool.key()), Some(tool));
        }
        assert_eq!(MapTool::from_key(egui::Key::Q), None);
    }

    /// The tool the map carries out follows the placement side first, then the terrain state.
    #[test]
    fn the_active_tool_reads_both_editors() {
        let mut terrain = TerrainEditor::new();
        let mut place = PlaceState::new();
        assert_eq!(
            active(&terrain, &place),
            MapTool::Sculpt,
            "the default brush"
        );
        terrain.tool_released = true;
        assert_eq!(active(&terrain, &place), MapTool::Select);
        terrain.tool_released = false;
        terrain.tool = Tool::Water;
        assert_eq!(active(&terrain, &place), MapTool::Water);
        terrain.tool = Tool::Measure;
        assert_eq!(active(&terrain, &place), MapTool::Measure);

        place.held = Some(Pick::new(Family::Unit, 5, "Grunt"));
        assert_eq!(active(&terrain, &place), MapTool::Place);
        place.held = Some(Pick::new(Family::StartPoint, 0, "Start point"));
        assert_eq!(active(&terrain, &place), MapTool::StartPoints);
        place.held = Some(Pick::new(Family::Portal, 0, "Portal"));
        assert_eq!(active(&terrain, &place), MapTool::Portals);
    }

    /// Picking a ground tool takes the pointer and lets a held placement go; a second pick of the
    /// same tool releases it (owner, 2026-11-26).
    #[test]
    fn a_second_pick_releases_the_tool() {
        let mut terrain = TerrainEditor::new();
        let mut place = PlaceState::new();
        place.held = Some(Pick::new(Family::Building, 5, "Sawmill"));
        let applied = pick(MapTool::Paint, &mut terrain, &mut place);
        assert!(place.held.is_none(), "the held building let go");
        assert_eq!(terrain.tool, Tool::Paint);
        assert!(!terrain.tool_released);
        assert!(!applied.released);
        let applied = pick(MapTool::Paint, &mut terrain, &mut place);
        assert!(terrain.tool_released, "the second click released it");
        assert!(applied.released);
        assert_eq!(active(&terrain, &place), MapTool::Select);
    }

    /// Start points and portals arm straight from the strip; a second click lets them go.
    #[test]
    fn the_start_point_and_portal_tools_arm_a_placement() {
        let mut terrain = TerrainEditor::new();
        let mut place = PlaceState::new();
        place.new_start_name = "Player 1".to_string();
        pick(MapTool::StartPoints, &mut terrain, &mut place);
        assert_eq!(active(&terrain, &place), MapTool::StartPoints);
        let held = place.held.clone().expect("a start point is held");
        assert_eq!(held.family, Family::StartPoint);
        assert!(held.name.contains("Player 1"), "{}", held.name);
        pick(MapTool::StartPoints, &mut terrain, &mut place);
        assert!(place.held.is_none(), "the second click let it go");

        pick(MapTool::Portals, &mut terrain, &mut place);
        assert_eq!(active(&terrain, &place), MapTool::Portals);
        assert_eq!(
            place.held.as_ref().map(|pick| pick.family),
            Some(Family::Portal)
        );
    }

    /// Place with nothing held opens the Buildings palette so a pick is one click away; Select
    /// lets a held type go.
    #[test]
    fn place_opens_the_palette_and_select_lets_go() {
        let mut terrain = TerrainEditor::new();
        let mut place = PlaceState::new();
        place.open_category = None;
        pick(MapTool::Place, &mut terrain, &mut place);
        assert_eq!(place.open_category, Some(Family::Building));
        assert_eq!(active(&terrain, &place), MapTool::Select);
        place.held = Some(Pick::new(Family::Unit, 5, "Grunt"));
        pick(MapTool::Select, &mut terrain, &mut place);
        assert!(place.held.is_none());
        assert!(terrain.tool_released);
    }

    /// The strip draws its eight buttons and answers a click on one of them.
    #[test]
    fn the_strip_draws_and_answers_a_click() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let answer = strip(ui, egui::pos2(10.0, 10.0), MapTool::Sculpt);
            assert_eq!(answer, None, "no pointer, no click");
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty(), "the strip drew nothing");
        assert!(height() > 0.0 && WIDTH > BUTTON);
    }
}
