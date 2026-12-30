// SPDX-License-Identifier: GPL-3.0-or-later
//! The tech graph's canvas and node inspector (UX-12).
//!
//! The canvas is one box per building of the faction model, its `DependentBuildingID` the edge,
//! and the selected node's facts in the inspector on the right: role, requirement, hit points,
//! build work, costs and what it produces. Every change goes through [`TableDoc`] (the same
//! calls the row list makes), so an edit here is an ordinary overlay edit; only the dragged node
//! positions and the camera are the graph's own ([`super::layout`], the project folder).
//!
//! The loop, missing-prerequisite and unreachable marks are [`super::TechGraph::issues`] — the
//! same analysis the faction checklist's reachability rule reads.

use super::{
    bounds, positions, Drag, IssueKind, TechGraph, TechMode, TechState, NODE_SIZE, ZOOM_RANGE,
};
use crate::dbedit::buildtree::{self, BuildNode, ProductKind};
use crate::dbedit::model::TableDoc;
use crate::dbedit::view::costs_text;
use crate::faction::model::UPGRADE_EXTENSION;
use crate::ui::icons::Icon;
use crate::ui::style::{self};
use crate::ui::widgets::{
    self, badge, property_row, BadgeTone, ButtonKind, ListRow, PaneSide, PropertyField,
    PropertyState,
};
use egui::{FontId, Pos2, Rect, Sense, Shape, Stroke, Vec2};
use serde_json::Value;

/// The canvas's height (the inspector and the status line stay beside and below it).
const CANVAS_HEIGHT: f32 = 470.0;
/// The least height the graph keeps in a short window.
const CANVAS_LEAST: f32 = 170.0;
/// The room the status line under the graph takes.
const STATUS_HEIGHT: f32 = 28.0;
/// The inspector's width, and the share it may take of a narrow pane.
const INSPECTOR_WIDTH: f32 = 322.0;
/// The socket's radius, in graph units.
const SOCKET_RADIUS: f32 = 7.0;
/// How many products a node lists before "+N more".
const NODE_PRODUCTS: usize = 2;

/// A deferred edit the section collected this frame (applied after the UI borrow ends).
enum Edit {
    Requires(u16, u16),
    Life(u16, u16),
    Cost(u16, usize, u16),
    AddCost(u16),
    RemoveCost(u16, usize),
    AddUnit(u16, u16),
    RemoveUnit(u16, u16),
    DetachUpgrade(u16),
    /// A research row's cost column edited (the column number 1..=7 in record order, not a
    /// good id; what each column is paid as is `buildtree::UPGRADE_COST_COLUMNS` — the
    /// faction-editor gaps: research details editable here).
    UpgradeCost(u16, u8, u16),
    /// A research row's `ProductionTime` edited in ms (RTS-01: the game's countdown is
    /// `ms * 10 / 1000` ticks).
    UpgradeTime(u16, u32),
    /// A research row's icon mesh (`MeshName`) edited.
    UpgradeIcon(u16, String),
    /// A research row deleted: the `2036` row and its `2035` engine-extension row (a copied
    /// row is the mod's own; the faction-editor gaps: research can be deleted, not only
    /// detached).
    DeleteUpgrade(u16),
    AddUpgrade(u16, u16),
    AddBuilding(u8),
    RemoveBuilding(u16),
    Model(u16, u16),
}

impl Edit {
    /// The step's sentence in the project History: the building in words, not the table's key.
    fn step_name(&self, doc: &TableDoc) -> String {
        fn building(doc: &TableDoc, id: u16) -> String {
            let name = doc.display_name(buildtree::BUILDINGS, i64::from(id));
            if name.trim().is_empty() {
                format!("building {id}")
            } else {
                name
            }
        }
        fn unit(doc: &TableDoc, id: u16) -> String {
            let name = doc.display_name(buildtree::UNITS, i64::from(id));
            if name.trim().is_empty() {
                format!("unit {id}")
            } else {
                name
            }
        }
        match self {
            Edit::Requires(b, requires) => {
                if *requires == 0 {
                    format!("{}: no prerequisite building", building(doc, *b))
                } else {
                    format!("{}: needs {}", building(doc, *b), building(doc, *requires))
                }
            }
            Edit::Life(b, life) => format!("{}: hit points {life}", building(doc, *b)),
            Edit::Cost(b, index, amount) => {
                format!("{}: cost {} = {amount}", building(doc, *b), index + 1)
            }
            Edit::AddCost(b) => format!("{}: one more cost", building(doc, *b)),
            Edit::RemoveCost(b, index) => {
                format!("{}: cost {} removed", building(doc, *b), index + 1)
            }
            Edit::AddUnit(b, u) => {
                format!("{}: produces {}", building(doc, *b), unit(doc, *u))
            }
            Edit::RemoveUnit(b, u) => format!(
                "{}: {} no longer produced",
                building(doc, *b),
                unit(doc, *u)
            ),
            Edit::DetachUpgrade(u) => format!("upgrade {u}: no building"),
            Edit::UpgradeCost(u, column, amount) => {
                let good = buildtree::UPGRADE_COST_COLUMNS
                    .get(usize::from(*column - 1))
                    .map_or(0, |(_, good)| *good);
                format!("upgrade {u}: cost {} = {amount}", good_name(doc, good))
            }
            Edit::UpgradeTime(u, time) => format!(
                "upgrade {u}: research time {} ticks ({} s)",
                time / 100,
                time / 1000
            ),
            Edit::UpgradeIcon(u, mesh) => format!("upgrade {u}: icon mesh {mesh}"),
            Edit::DeleteUpgrade(u) => format!("upgrade {u}: deleted"),
            Edit::AddUpgrade(b, u) => format!("{}: research {u} added", building(doc, *b)),
            Edit::AddBuilding(race) => format!("race {race}: a new building"),
            Edit::RemoveBuilding(b) => format!("{}: removed", building(doc, *b)),
            Edit::Model(b, source) => {
                format!("{}: model #{source}", building(doc, *b))
            }
        }
    }
}

/// Draw the faction's Buildings & tech section. Returns whether it changed a table.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    race: u8,
    state: &mut TechState,
    install: &str,
    revision: u64,
    models: &mut std::collections::BTreeMap<u16, u16>,
    library: &[crate::faction::artifacts::ModelChoice],
    pending: &mut Option<crate::faction::artifacts::ScriptArtifacts>,
) -> bool {
    let theme = style::theme(ui.ctx());
    state.show_race(race);
    let graph = match state.tech_graph(doc, race, revision) {
        Ok(graph) => graph,
        Err(error) => {
            ui.colored_label(theme.error, format!("the tech graph: {error}"));
            return false;
        }
    };
    let graph = graph.as_ref();
    if graph.tree.nodes.is_empty() {
        // Creature and neutral races have a race row but no building kit: no graph to draw.
        ui.label(
            egui::RichText::new("this race has no buildings to graph")
                .small()
                .color(theme.mute),
        );
        return false;
    }
    state.keep_selection(graph);
    if state.selected.is_none() {
        // The inspector always shows a node: the first of the tree (a root or the small HQ).
        state.selected = graph.tree.nodes.first().map(|node| node.building);
    }
    let mut edit: Option<Edit> = None;

    header(ui, graph, state, &mut edit);
    if let Some((is_error, text)) = state.notice.as_ref() {
        ui.colored_label(
            if *is_error { theme.error } else { theme.ok },
            text.as_str(),
        );
    }
    ui.separator();

    let area = ui.available_rect_before_wrap();
    let inspector_width = INSPECTOR_WIDTH.min((area.width() * 0.45).max(160.0));
    let row_width = (area.width() - inspector_width - style::SPACE_2).max(160.0);
    // The status line and the building library under the graph keep their own room.
    let below = STATUS_HEIGHT + crate::faction::try_map::LIBRARY_HEIGHT;
    let height = CANVAS_HEIGHT.min((area.height() - below).max(CANVAS_LEAST));
    let canvas_rect = Rect::from_min_size(area.min, Vec2::new(row_width, height));
    // The inspector runs down beside the status line and the library, which keep the canvas's
    // width: at the canvas's height its first fields were cut in half.
    let inspector_rect = Rect::from_min_max(
        egui::pos2(canvas_rect.max.x + style::SPACE_2, area.min.y),
        egui::pos2(area.max.x, area.max.y.max(area.min.y + height)),
    );
    state.below_width = row_width;
    match state.mode {
        TechMode::Graph => {
            canvas(
                ui,
                doc,
                graph,
                state,
                install,
                revision,
                canvas_rect,
                &mut edit,
            );
        }
        TechMode::List => list(ui, doc, graph, state, canvas_rect),
    }
    inspector(
        ui,
        doc,
        graph,
        state,
        inspector_rect,
        &mut edit,
        models,
        library,
    );
    ui.advance_cursor_after_rect(Rect::from_min_size(
        area.min,
        Vec2::new(area.width(), height),
    ));
    ui.scope(|ui| {
        ui.set_max_width(row_width);
        status_line(ui, graph, state);
    });

    if let Some(edit) = edit {
        if let Edit::Model(building, source) = edit {
            let mut artifacts = pending
                .take()
                .unwrap_or_else(|| crate::faction::artifacts::ScriptArtifacts::from_doc(doc));
            match crate::faction::edits::set_building_model(
                doc,
                &mut artifacts,
                race,
                building,
                source,
            ) {
                Ok(_) => {
                    *pending = Some(artifacts);
                    models.insert(building, source);
                    state.notice = None;
                    return true;
                }
                Err(error) => {
                    *pending = Some(artifacts);
                    state.notice = Some((true, error));
                    return false;
                }
            }
        }
        match apply(doc, edit, state, race) {
            Ok(()) => {
                state.notice = None;
                return true;
            }
            Err(error) => state.notice = Some((true, error)),
        }
    }
    false
}

/// The section's title, the Graph/List switch and the graph's buttons.
fn header(ui: &mut egui::Ui, graph: &TechGraph, state: &mut TechState, edit: &mut Option<Edit>) {
    let theme = style::theme(ui.ctx());
    // Two lines: the title with its summary, then the view switch and the graph's commands. One
    // line does not fit the centre column, and the commands covered the switch.
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("Buildings & tech")
                .strong()
                .size(style::HEADING)
                .color(theme.text),
        );
        ui.label(
            egui::RichText::new(format!(
                "{} building{} · buildings, costs, units and research",
                graph.tree.nodes.len(),
                crate::ui::widgets::plural_suffix(graph.tree.nodes.len())
            ))
            .small()
            .color(theme.mute),
        );
    });
    ui.horizontal(|ui| {
        let mut mode = state.mode;
        if let Some(picked) = widgets::segmented(
            ui,
            &mut mode,
            &[TechMode::Graph, TechMode::List],
            |mode| match mode {
                TechMode::Graph => "Graph".to_string(),
                TechMode::List => "List".to_string(),
            },
        ) {
            state.mode = picked;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::Grid),
                "Fit",
                true,
                "pan and zoom so the whole tree is visible",
            )
            .clicked()
            {
                state.graph.fit_all = true;
                state.graph.fitted = None;
                state.graph.pan = None;
            }
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::Undo),
                "Auto layout",
                true,
                "forget this race's dragged positions and lay the tree out by prerequisite depth",
            )
            .clicked()
            {
                state.graph.layouts.reset(graph.race);
                state.graph.fitted = None;
            }
            if widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Plus),
                "Add building",
                true,
                "a new building row of this race, with no prerequisite",
            )
            .clicked()
            {
                *edit = Some(Edit::AddBuilding(graph.race));
            }
        });
    });
}

/// The status line under the graph: the loop-free check and the problems, each with Show.
fn status_line(ui: &mut egui::Ui, graph: &TechGraph, state: &mut TechState) {
    let theme = style::theme(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        if graph.issues.is_empty() {
            badge(ui, BadgeTone::Ok, "loop-free");
            ui.label(
                egui::RichText::new("every building can be reached")
                    .small()
                    .color(theme.dim),
            );
            return;
        }
        for issue in &graph.issues {
            let (tone, word, icon) = match issue.kind {
                IssueKind::Loop => (BadgeTone::Error, "loop", Icon::Alert),
                IssueKind::MissingRequirement => {
                    (BadgeTone::Error, "missing requirement", Icon::Alert)
                }
                IssueKind::Unreachable => (BadgeTone::Warn, "unreachable", Icon::Info),
            };
            badge(ui, tone, &format!("{}  {word}", icon.glyph()));
            ui.label(egui::RichText::new(&issue.message).small().color(theme.dim));
            if ui
                .small_button("Show")
                .on_hover_text("select the first building of this problem")
                .clicked()
            {
                state.selected = issue.buildings.first().copied();
                state.mode = TechMode::Graph;
            }
            ui.separator();
        }
    });
}

/// The pan that centres the node at `at` (graph units) in `canvas`, or `None` when the whole card
/// is on show already.
fn revealed_pan(canvas: Rect, pan: Vec2, zoom: f32, at: Pos2) -> Option<Vec2> {
    let size = Vec2::new(NODE_SIZE[0], NODE_SIZE[1]) * zoom;
    let card = Rect::from_min_size(canvas.min + pan + at.to_vec2() * zoom, size);
    if canvas.shrink(style::SPACE_1).contains_rect(card) {
        return None;
    }
    Some(canvas.size() * 0.5 - size * 0.5 - at.to_vec2() * zoom)
}

/// The graph canvas: pan/zoom, node drags, requirement edges and the selected node.
#[allow(clippy::too_many_arguments)]
fn canvas(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    graph: &TechGraph,
    state: &mut TechState,
    install: &str,
    revision: u64,
    rect: Rect,
    edit: &mut Option<Edit>,
) {
    let theme = style::theme(ui.ctx());
    let mut area = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let (response, painter) = area.allocate_painter(rect.size(), Sense::click_and_drag());
    let rect = response.rect;

    let auto = positions(&graph.tree, &state.graph.layouts);
    let world = bounds(&auto).unwrap_or(Rect::from_min_size(Pos2::ZERO, Vec2::ZERO));

    let old_zoom = state.graph.zoom();
    let zoom_delta = ui.input(|i| i.zoom_delta().max(1.0).powf(0.6).min(1.6));
    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
    let mut zoom = old_zoom;
    if response.hovered() && (zoom_delta != 1.0 || scroll != 0.0) {
        let factor = (zoom_delta * (1.0 + scroll / 600.0)).clamp(0.5, 2.0);
        zoom = (old_zoom * factor).clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end());
    }
    let pointer = response.interact_pointer_pos();

    // Fit the tree when it is new on screen (a race switch, a "fit", the first frame). A full
    // race's tree is wider than the pane at a readable size, so a fresh race opens on the
    // tree's top-left (its headquarters and start roots) at the readable minimum; the Fit
    // button asks for the whole tree at once, and panning/zooming reaches the rest.
    if state.graph.fitted != Some(graph.race) || state.graph.pan.is_none() {
        let content = world.size();
        if content.x > 0.0 && rect.width() > 0.0 {
            let fit = (rect.width() / (content.x + NODE_SIZE[0]))
                .min(rect.height() / (content.y + NODE_SIZE[1]));
            if state.graph.fit_all {
                let z = fit.clamp(*ZOOM_RANGE.start(), 1.5);
                state.graph.zoom = z;
                state.graph.pan = Some(
                    rect.center().to_vec2() - rect.min.to_vec2() - (world.center().to_vec2() * z),
                );
            } else {
                let z = fit.clamp(0.8, 1.5);
                state.graph.zoom = z;
                state.graph.pan =
                    Some(egui::vec2(style::SPACE_2, style::SPACE_2) - world.min.to_vec2() * z);
            }
            state.graph.fit_all = false;
        }
        state.graph.fitted = Some(graph.race);
    }
    // A building just added is brought into view: the pan centres it when the canvas does not
    // already show the whole card.
    if let Some(at) = state
        .graph
        .reveal
        .take()
        .and_then(|building| auto.get(&building).copied())
    {
        let pan = state.graph.pan.unwrap_or_default();
        if let Some(pan) = revealed_pan(rect, pan, zoom, Pos2::new(at[0], at[1])) {
            state.graph.pan = Some(pan);
        }
    }
    let pan = state.graph.pan.unwrap_or_default();

    let to_screen = |at: Pos2| rect.min + pan + Vec2::new(at.x, at.y) * zoom;
    let to_world = |at: Pos2| (at - rect.min - pan) / zoom;
    let zoomed = |n: f32| n * zoom.max(0.6);
    let node_rect =
        |at: Pos2| Rect::from_min_size(to_screen(at), Vec2::new(NODE_SIZE[0], NODE_SIZE[1]) * zoom);
    let hit_node = |at: Pos2, skip: u16| -> Option<u16> {
        for node in graph.tree.nodes.iter().rev() {
            if node.building == skip {
                continue;
            }
            let Some(position) = auto.get(&node.building) else {
                continue;
            };
            if node_rect(Pos2::new(position[0], position[1])).contains(at) {
                return Some(node.building);
            }
        }
        None
    };

    // ---- input --------------------------------------------------------------------
    if let Some(at) = pointer {
        if response.drag_started() {
            if let Some(building) = hit_node(at, 0) {
                // A press on the node's socket rewires its prerequisite; anywhere else moves it.
                let world = auto.get(&building).copied().unwrap_or([0.0, 0.0]);
                let socket = to_screen(Pos2::new(world[0] + 10.0, world[1] + 10.0));
                if at.distance(socket) < SOCKET_RADIUS * 3.0 {
                    state.graph.drag = Some(Drag::Edge(building));
                } else {
                    state.graph.drag = Some(Drag::Node(
                        building,
                        to_world(at) - Vec2::new(world[0], world[1]),
                    ));
                }
                state.selected = Some(building);
            } else {
                state.graph.drag = Some(Drag::Pan(pan));
            }
        }
        if response.dragged() {
            match state.graph.drag {
                Some(Drag::Pan(start)) => {
                    state.graph.pan = Some(start + response.drag_delta());
                }
                Some(Drag::Node(building, offset)) => {
                    let world = to_world(at) - offset;
                    state
                        .graph
                        .layouts
                        .stage(graph.race, building, [world.x, world.y]);
                }
                Some(Drag::Edge(_)) | None => {}
            }
        }
        if response.drag_stopped() {
            if let Some(Drag::Edge(building)) = state.graph.drag {
                if let Some(target) = hit_node(at, building) {
                    *edit = Some(Edit::Requires(building, target));
                }
            }
            state.graph.layouts.flush();
            state.graph.drag = None;
        }
    }

    if zoom != old_zoom {
        if let Some(at) = pointer {
            let local = at - rect.min;
            let world_at = (local - pan) / old_zoom;
            state.graph.pan = Some(local - world_at * zoom);
        }
        state.graph.zoom = zoom;
    }

    // ---- draw ---------------------------------------------------------------------
    painter.rect_filled(rect, 6.0, theme.bg0);
    painter.rect_stroke(
        rect,
        6.0,
        Stroke::new(1.0, theme.line_strong),
        egui::StrokeKind::Inside,
    );
    // The mockup's dot grid, anchored to the pan so it moves with the tree.
    if zoom >= 0.5 {
        let step = 22.0 * zoom.clamp(0.6, 1.4);
        let mut x = rect.left() + pan.x.rem_euclid(step);
        while x < rect.right() {
            let mut y = rect.top() + pan.y.rem_euclid(step);
            while y < rect.bottom() {
                painter.circle_filled(Pos2::new(x, y), 1.0, theme.bg3);
                y += step;
            }
            x += step;
        }
    }

    // The edges: a parent's bottom edge to its dependent's top edge, one curve each. A cycle's
    // closing edge is red. A building that requires itself has no second node to end at, so it
    // gets a small red loop arc on its right edge instead of a line through the card.
    for node in &graph.tree.nodes {
        if node.requires == 0 {
            continue;
        }
        if node.requires == node.building {
            if let Some(at) = auto.get(&node.building) {
                let r = node_rect(Pos2::new(at[0], at[1]));
                let center = Pos2::new(r.right(), r.center().y);
                let radius = 14.0 * zoom.max(0.6);
                let steps = 16;
                let mut points = Vec::with_capacity(steps + 1);
                for step in 0..=steps {
                    let angle = (-80.0 + 160.0 * (step as f32 / steps as f32)).to_radians();
                    points.push(Pos2::new(
                        center.x + angle.cos() * radius,
                        center.y + angle.sin() * radius,
                    ));
                }
                painter.add(Shape::line(points, Stroke::new(2.0, theme.error)));
            }
            continue;
        }
        let (Some(child), Some(parent)) = (auto.get(&node.building), auto.get(&node.requires))
        else {
            continue;
        };
        let from = to_screen(Pos2::new(
            parent[0] + NODE_SIZE[0] / 2.0,
            parent[1] + NODE_SIZE[1],
        ));
        let to = to_screen(Pos2::new(child[0] + NODE_SIZE[0] / 2.0, child[1]));
        let mid = (from.y + to.y) / 2.0;
        let color = if node.cycle || in_loop(graph, node.building) {
            theme.error
        } else if state.selected == Some(node.building) || state.selected == Some(node.requires) {
            theme.accent
        } else {
            theme.mute
        };
        let stroke = Stroke::new(
            if state.selected == Some(node.building) {
                2.5
            } else {
                1.5
            },
            color,
        );
        painter.add(Shape::line(
            cubic_points(from, Pos2::new(from.x, mid), Pos2::new(to.x, mid), to),
            stroke,
        ));
        let head = [
            to,
            Pos2::new(to.x - 5.0 * zoom.max(0.6), to.y - 7.0 * zoom.max(0.6)),
            Pos2::new(to.x + 5.0 * zoom.max(0.6), to.y - 7.0 * zoom.max(0.6)),
        ];
        painter.add(Shape::convex_polygon(head.to_vec(), color, Stroke::NONE));
    }

    // The edge a socket drag is rewiring, drawn to the pointer with the drop target lit.
    if let Some(at) = pointer {
        if let Some(Drag::Edge(source)) = state.graph.drag {
            if let Some(world) = auto.get(&source) {
                let from = to_screen(Pos2::new(
                    world[0] + NODE_SIZE[0] / 2.0,
                    world[1] + NODE_SIZE[1],
                ));
                painter.add(Shape::line(vec![from, at], Stroke::new(2.0, theme.accent)));
                if let Some(target) = hit_node(at, source) {
                    if let Some(target_world) = auto.get(&target) {
                        painter.rect_stroke(
                            node_rect(Pos2::new(target_world[0], target_world[1])),
                            6.0,
                            Stroke::new(2.0, theme.accent),
                            egui::StrokeKind::Outside,
                        );
                    }
                }
            }
        }
    }

    // The nodes, the selected one last so it sits on top.
    let mut order: Vec<&BuildNode> = graph.tree.nodes.iter().collect();
    order.sort_by_key(|node| state.selected == Some(node.building));
    for node in &order {
        let Some(at) = auto.get(&node.building) else {
            continue;
        };
        let is_hq = graph
            .headquarters
            .iter()
            .any(|(id, _)| *id == node.building);
        draw_node(
            &painter,
            ui.ctx(),
            doc,
            graph,
            state,
            node,
            node_rect(Pos2::new(at[0], at[1])),
            zoom,
            zoomed,
            is_hq,
            install,
            revision,
        );
    }
}

/// One box: its icon, name, role, costs, products, headquarters badge, prerequisite socket and
/// its problem line.
#[allow(clippy::too_many_arguments)]
fn draw_node(
    painter: &egui::Painter,
    ctx: &egui::Context,
    doc: &TableDoc,
    graph: &TechGraph,
    state: &mut TechState,
    node: &BuildNode,
    rect: Rect,
    zoom: f32,
    zoomed: impl Fn(f32) -> f32,
    is_hq: bool,
    install: &str,
    revision: u64,
) {
    let theme = style::theme(ctx);
    let selected = state.selected == Some(node.building);
    let issues = graph.issues_of(node.building);
    let has_error = issues
        .iter()
        .any(|issue| issue.kind != IssueKind::Unreachable);
    painter.rect_filled(
        rect,
        6.0,
        if selected { theme.accent_bg } else { theme.bg2 },
    );
    painter.rect_stroke(
        rect,
        6.0,
        Stroke::new(
            if selected { 2.0 } else { 1.0 },
            if has_error {
                theme.error
            } else if selected {
                theme.accent
            } else {
                theme.line_strong
            },
        ),
        egui::StrokeKind::Inside,
    );
    let clip = painter.clone().with_clip_rect(rect.shrink(1.0));

    // The icon starts right of the socket; the name right of the icon.
    let left = rect.left() + zoomed(20.0);
    let icon_side = zoomed(30.0);
    let icon_rect = Rect::from_min_size(
        Pos2::new(left, rect.top() + zoomed(8.0)),
        Vec2::splat(icon_side),
    );
    let texture = state.graph.icon(
        ctx,
        std::path::Path::new(install),
        doc,
        node.building,
        revision,
    );
    if let Some(texture) = texture {
        clip.image(
            texture.id(),
            icon_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            theme.white,
        );
    } else {
        // No picture to show: the plain building mark, never an empty box.
        clip.rect_filled(icon_rect, 3.0, theme.bg3);
        clip.text(
            icon_rect.center(),
            egui::Align2::CENTER_CENTER,
            Icon::Building.glyph(),
            FontId::proportional(zoomed(18.0)),
            theme.mute,
        );
    }
    let text_x = icon_rect.right() + zoomed(6.0);
    let name_right = if is_hq {
        rect.right() - zoomed(36.0)
    } else {
        rect.right() - zoomed(4.0)
    };
    // A long name takes a second line; only a third would be cut (with an ellipsis).
    let mut job = egui::text::LayoutJob::simple(
        node.name.clone(),
        FontId::proportional(zoomed(12.0)),
        theme.text,
        (name_right - text_x).max(1.0),
    );
    job.wrap.max_rows = 2;
    let name = clip.layout_job(job);
    let mut text_y = rect.top() + zoomed(7.0);
    let name_height = name.size().y;
    clip.galley(Pos2::new(text_x, text_y), name, theme.text);
    text_y += name_height + zoomed(1.0);
    clip.text(
        Pos2::new(text_x, text_y),
        egui::Align2::LEFT_TOP,
        format!("#{} · {}", node.building, graph.role(node.building)),
        FontId::proportional(zoomed(9.0)),
        theme.mute,
    );

    // Below the icon and the role line, row by row, so no line overlaps another.
    text_y = icon_rect.bottom().max(text_y + zoomed(11.0)) + zoomed(3.0);
    clip.text(
        Pos2::new(rect.left() + zoomed(8.0), text_y),
        egui::Align2::LEFT_TOP,
        costs_text(doc, &node.costs),
        FontId::proportional(zoomed(10.0)),
        theme.ok,
    );
    text_y += zoomed(14.0);
    let shown = if node.products.len() > NODE_PRODUCTS {
        NODE_PRODUCTS.saturating_sub(1)
    } else {
        node.products.len()
    };
    for product in node.products.iter().take(shown) {
        let mark = match product.kind {
            ProductKind::ArmyUnit => "unit",
            ProductKind::Upgrade => "research",
        };
        let name = if product.name.is_empty() {
            format!("{mark} #{}", product.id)
        } else {
            format!("{mark} {}", product.name)
        };
        clip.text(
            Pos2::new(rect.left() + zoomed(8.0), text_y),
            egui::Align2::LEFT_TOP,
            name,
            FontId::proportional(zoomed(9.5)),
            theme.dim,
        );
        text_y += zoomed(13.0);
    }
    if node.products.len() > NODE_PRODUCTS {
        clip.text(
            Pos2::new(rect.left() + zoomed(8.0), text_y),
            egui::Align2::LEFT_TOP,
            format!("+{} more", node.products.len().saturating_sub(shown)),
            FontId::proportional(zoomed(9.0)),
            theme.mute,
        );
    }
    if is_hq {
        let badge_text = "HQ".to_string();
        let size = zoomed(9.0);
        let galley =
            clip.layout_no_wrap(badge_text.clone(), FontId::proportional(size), theme.text);
        let width = galley.size().x + zoomed(8.0);
        let badge_rect = Rect::from_min_size(
            Pos2::new(rect.right() - width - zoomed(6.0), rect.top() + zoomed(6.0)),
            Vec2::new(width, zoomed(14.0)),
        );
        clip.rect_filled(badge_rect, 3.0, theme.blue_bg);
        clip.text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            &badge_text,
            FontId::proportional(size),
            theme.blue,
        );
    }
    // The prerequisite socket: drag it onto another building to rewire.
    let socket = Pos2::new(rect.left() + zoomed(10.0), rect.top() + zoomed(10.0));
    let socket_color = if node.requires != 0 {
        theme.accent
    } else {
        theme.mute
    };
    clip.circle_filled(socket, SOCKET_RADIUS * zoom.max(0.6), socket_color);
    if node.requires != 0 {
        let label = if node.requires_name.is_empty() {
            format!("needs #{}", node.requires)
        } else {
            format!("needs {}", node.requires_name)
        };
        clip.text(
            Pos2::new(rect.left() + zoomed(8.0), rect.bottom() - zoomed(24.0)),
            egui::Align2::LEFT_BOTTOM,
            label,
            FontId::proportional(zoomed(8.5)),
            theme.dim,
        );
    }
    if let Some(issue) = issues.first() {
        let (text, color) = match issue.kind {
            IssueKind::Loop => ("prerequisite loop", theme.error),
            IssueKind::MissingRequirement => ("missing prerequisite", theme.error),
            IssueKind::Unreachable => ("unreachable", theme.warn),
        };
        clip.text(
            Pos2::new(rect.left() + zoomed(8.0), rect.bottom() - zoomed(12.0)),
            egui::Align2::LEFT_BOTTOM,
            text,
            FontId::proportional(zoomed(8.5)),
            color,
        );
    }
}

/// Whether a building is one of a loop's members.
fn in_loop(graph: &TechGraph, building: u16) -> bool {
    graph
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::Loop && issue.buildings.contains(&building))
}

/// The tree as an indented list (the Graph/List switch's List body).
fn list(ui: &mut egui::Ui, doc: &TableDoc, graph: &TechGraph, state: &mut TechState, rect: Rect) {
    let theme = style::theme(ui.ctx());
    let mut area = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    egui::Frame::NONE
        .fill(theme.bg0)
        .stroke(Stroke::new(1.0, theme.line_strong))
        .inner_margin(egui::Margin::same(style::SPACE_2 as i8))
        .show(&mut area, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("tech_list")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for node in &graph.tree.nodes {
                        let indent = node.depth as f32 * 14.0;
                        ui.horizontal(|ui| {
                            ui.add_space(indent);
                            let subtitle = format!(
                                "{} · {}",
                                graph.subtitle(node),
                                costs_text(doc, &node.costs)
                            );
                            let title = node.name.as_str();
                            let warning = graph.issues_of(node.building).first().map(|issue| {
                                let (word, tone) = match issue.kind {
                                    IssueKind::Loop => ("loop", BadgeTone::Error),
                                    IssueKind::MissingRequirement => {
                                        ("missing requirement", BadgeTone::Error)
                                    }
                                    IssueKind::Unreachable => ("unreachable", BadgeTone::Warn),
                                };
                                (word, tone)
                            });
                            let row = ListRow {
                                icon: Some(
                                    if graph
                                        .headquarters
                                        .iter()
                                        .any(|(id, _)| *id == node.building)
                                    {
                                        Icon::Home
                                    } else {
                                        Icon::Building
                                    },
                                ),
                                selected: state.selected == Some(node.building),
                                subtitle: Some(subtitle.as_str()),
                                badge: warning,
                                ..ListRow::new(title)
                            };
                            if widgets::list_row(
                                ui,
                                egui::Id::unique(("tech_list_row", node.building)),
                                row,
                            )
                            .clicked()
                            {
                                state.selected = Some(node.building);
                            }
                        });
                    }
                });
        });
}

/// The inspector: the selected node's role, requirement, hit points, build work, costs,
/// products and problems.
#[allow(clippy::too_many_arguments)]
fn inspector(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    graph: &TechGraph,
    state: &mut TechState,
    rect: Rect,
    edit: &mut Option<Edit>,
    models: &mut std::collections::BTreeMap<u16, u16>,
    library: &[crate::faction::artifacts::ModelChoice],
) {
    let theme = style::theme(ui.ctx());
    let mut area = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    widgets::pane(
        &mut area,
        PaneSide::Inspector,
        Some(Icon::Info),
        "Inspector",
        None,
        |ui| {
            // A scripted scroll (`faction:scroll=N`) lands the inspector on the section the
            // scenario shows; consumed on this frame only.
            let scripted_scroll = state.pending_scroll.take();
            let mut scroll_area = egui::ScrollArea::vertical()
                .id_salt("tech_inspector")
                .auto_shrink([false, false]);
            if let Some(offset) = scripted_scroll {
                scroll_area = scroll_area.vertical_scroll_offset(offset);
            }
            scroll_area.show(ui, |ui| {
                    let Some(node) = state.selected.and_then(|id| graph.node(id)).cloned() else {
                        ui.label(
                            egui::RichText::new("Pick a building on the canvas or in the list.")
                                .small()
                                .color(theme.mute),
                        );
                        ui.add_space(style::SPACE_2);
                        issues_block(ui, graph, state);
                        return;
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!("{} #{}", node.name, node.building))
                                .strong()
                                .color(theme.text),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        badge(ui, BadgeTone::Accent, &graph.role(node.building));
                        if node.cycle || in_loop(graph, node.building) {
                            badge(ui, BadgeTone::Error, "loop");
                        }
                        for issue in graph.issues_of(node.building) {
                            if issue.kind == IssueKind::Unreachable {
                                badge(ui, BadgeTone::Warn, "unreachable");
                            }
                        }
                    });
                    ui.add_space(style::SPACE_2);

                    // The prerequisite: one field, a dropdown of the race's buildings (RTS-01-10).
                    let label = match node.requires {
                        0 => "(nothing)".to_string(),
                        id if node.requires_name.is_empty() => format!("#{id}"),
                        id => format!("{} (#{id})", node.requires_name),
                    };
                    let baseline = baseline_requires(doc, graph, node.building);
                    let mut picked: Option<u16> = None;
                    property_row(
                        ui,
                        "Requires",
                        &PropertyState::new(&label, None),
                        PropertyField::Widget,
                        None,
                        "DependentBuildingID: a completed building of this type must stand first",
                        |ui| {
                            egui::ComboBox::from_id_salt(("tech_requires", node.building))
                                .selected_text(&label)
                                .width(ui.available_width().max(80.0))
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_label(node.requires == 0, "(nothing)")
                                        .clicked()
                                    {
                                        picked = Some(0);
                                        ui.close();
                                    }
                                    for other in &graph.tree.nodes {
                                        if other.building == node.building {
                                            continue;
                                        }
                                        if ui
                                            .selectable_label(
                                                node.requires == other.building,
                                                format!("{} (#{})", other.name, other.building),
                                            )
                                            .clicked()
                                        {
                                            picked = Some(other.building);
                                            ui.close();
                                        }
                                    }
                                });
                        },
                    );
                    if let Some(id) = picked {
                        *edit = Some(Edit::Requires(node.building, id));
                    }
                    if let Some((id, display)) =
                        baseline.as_ref().filter(|(id, _)| *id != node.requires)
                    {
                        if reset_hint(
                            ui,
                            &format!("was {display}"),
                            "put the game's original requirement back",
                        ) {
                            *edit = Some(Edit::Requires(node.building, *id));
                        }
                    }

                    // The model: the building's row in `script/sql_building.lua` chosen from the
                    // shipped library. The engine role (2033) stays, so the work place, tower
                    // crew and costs do not change; the 2030 footprint follows the new model.
                    let current_model = models.get(&node.building).copied();
                    let model_label = match current_model {
                        Some(source) => {
                            let name = doc.display_name(
                                crate::dbedit::buildtree::BUILDINGS,
                                i64::from(source),
                            );
                            if name.trim().is_empty() {
                                format!("#{source}")
                            } else {
                                format!("#{source} {}", name.trim())
                            }
                        }
                        None => "(copied model row)".to_string(),
                    };
                    let mut picked_model: Option<u16> = None;
                    property_row(
                        ui,
                        "Model",
                        &PropertyState::new(&model_label, None),
                        PropertyField::Widget,
                        None,
                        "sql_building.lua: the building's model row; the engine role (2033) stays",
                        |ui| {
                            egui::ComboBox::from_id_salt(("tech_model", node.building))
                                .selected_text(&model_label)
                                .width(ui.available_width().max(80.0))
                                .height(360.0)
                                .show_ui(ui, |ui| {
                                    for choice in library {
                                        let name = doc.display_name(
                                            crate::dbedit::buildtree::BUILDINGS,
                                            i64::from(choice.kind),
                                        );
                                        let name = name.trim();
                                        let label = if name.is_empty() {
                                            format!("#{}  {}", choice.kind, choice.meshes)
                                        } else {
                                            format!("#{} {}  {}", choice.kind, name, choice.meshes)
                                        };
                                        if ui
                                            .selectable_label(
                                                current_model == Some(choice.kind),
                                                label,
                                            )
                                            .on_hover_text(&choice.meshes)
                                            .clicked()
                                        {
                                            picked_model = Some(choice.kind);
                                            ui.close();
                                        }
                                    }
                                });
                        },
                    );
                    if let Some(source) = picked_model {
                        *edit = Some(Edit::Model(node.building, source));
                    }

                    let mut life = i64::from(node.life);
                    let baseline_life = baseline_u16(doc, node.building, "LifePoints");
                    let current_life = node.life.to_string();
                    property_row(
                        ui,
                        "Hit points",
                        &PropertyState::new(&current_life, None),
                        PropertyField::Widget,
                        None,
                        "LifePoints: the life a builder of level 1 raises",
                        |ui| {
                            ui.add(
                                egui::DragValue::new(&mut life)
                                    .range(0..=u16::MAX)
                                    .speed(1.0),
                            );
                        },
                    );
                    if let Some(was) = baseline_life.filter(|was| *was != node.life) {
                        if reset_hint(
                            ui,
                            &format!("was {was}"),
                            "put the game's original hit points back",
                        ) {
                            *edit = Some(Edit::Life(node.building, was));
                        }
                    }
                    match u16::try_from(life) {
                        Ok(life) if life != node.life => {
                            *edit = Some(Edit::Life(node.building, life));
                        }
                        _ => {}
                    }
                    property_row(
                ui,
                "Build work",
                &PropertyState::new(&node.work.to_string(), None),
                PropertyField::ReadOnly,
                None,
                "twice the cost sum; a builder's stroke takes one unit of work and adds life \
                 / work",
                |ui| {
                    ui.add(egui::Label::new(node.work.to_string()).truncate());
                },
            );
                    property_row(
                        ui,
                        "Workers",
                        &PropertyState::new(
                            &format!(
                                "{} · max {}",
                                crate::ui::widgets::plural(
                                    usize::from(node.worker_places),
                                    "place",
                                    "places"
                                ),
                                node.max_workers
                            ),
                            None,
                        ),
                        PropertyField::ReadOnly,
                        None,
                        "WorkerPlaces and MaxWorkers: where workers may stand and how many",
                        |ui| {
                            ui.add(
                                egui::Label::new(format!(
                                    "{} · max {}",
                                    crate::ui::widgets::plural(
                                        usize::from(node.worker_places),
                                        "place",
                                        "places"
                                    ),
                                    node.max_workers
                                ))
                                .truncate(),
                            );
                        },
                    );

                    ui.add_space(style::SPACE_2);
                    section(ui, "Cost");
                    for (index, cost) in node.costs.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let name = good_name(doc, cost.good);
                            ui.label(egui::RichText::new(name).small().color(theme.dim));
                            let mut amount = i64::from(cost.amount);
                            if ui
                                .add(
                                    egui::DragValue::new(&mut amount)
                                        .range(0..=u16::MAX)
                                        .speed(1.0),
                                )
                                .changed()
                            {
                                if let Ok(amount) = u16::try_from(amount) {
                                    *edit = Some(Edit::Cost(node.building, index, amount));
                                }
                            }
                            if ui
                                .small_button(Icon::Trash.glyph().to_string())
                                .on_hover_text("remove this cost row")
                                .clicked()
                            {
                                *edit = Some(Edit::RemoveCost(node.building, index));
                            }
                        });
                    }
                    if node.costs.is_empty() {
                        ui.label(
                            egui::RichText::new("no cost: the building is free")
                                .small()
                                .color(theme.mute),
                        );
                    }
                    if ui
                        .small_button(format!("{}  Add a cost", Icon::Plus.glyph()))
                        .on_hover_text("another cost row; wood at 0 to start")
                        .clicked()
                    {
                        *edit = Some(Edit::AddCost(node.building));
                    }

                    ui.add_space(style::SPACE_2);
                    section(ui, "Produces");
                    let mut remove: Option<(u16, bool)> = None;
                    let mut delete_upgrade: Option<u16> = None;
                    for product in &node.products {
                        ui.horizontal_wrapped(|ui| {
                            let (kind, name, tip) = match product.kind {
                                ProductKind::ArmyUnit => (
                                    "unit",
                                    if product.name.is_empty() {
                                        format!("#{}", product.id)
                                    } else {
                                        product.name.clone()
                                    },
                                    "remove the unit's training row for this building",
                                ),
                                ProductKind::Upgrade => (
                                    "research",
                                    if product.name.is_empty() {
                                        format!("#{}", product.id)
                                    } else {
                                        product.name.clone()
                                    },
                                    "clear the research's BuildingID: it sells from no building",
                                ),
                            };
                            ui.label(
                                egui::RichText::new(format!("{kind} {name}"))
                                    .small()
                                    .color(theme.dim),
                            );
                            ui.label(
                                egui::RichText::new(costs_text(doc, &product.costs))
                                    .small()
                                    .color(theme.mute),
                            );
                            ui.label(
                                egui::RichText::new(format!("{} tick{}",  product.ticks,  crate::ui::widgets::plural_suffix(product.ticks)))
                                    .small()
                                    .color(theme.mute),
                            );
                            if ui
                                .small_button(Icon::Trash.glyph().to_string())
                                .on_hover_text(tip)
                                .clicked()
                            {
                                remove = Some((product.id, product.kind == ProductKind::ArmyUnit));
                            }
                        });
                        // A research product's own details, editable here (the faction-editor
                        // gaps: cost, time and icon were Game-data-only, and delete was
                        // missing).
                        if product.kind == ProductKind::Upgrade {
                            ui.indent(("upgrade_details", product.id), |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (index, (field, good)) in
                                        buildtree::UPGRADE_COST_COLUMNS.iter().enumerate()
                                    {
                                        let column = u8::try_from(index + 1).unwrap_or(7);
                                        let mut amount = i64::from(super::u16_field(
                                            doc,
                                            buildtree::UPGRADES,
                                            product.id,
                                            field,
                                        ));
                                        let label = good_name(doc, *good).to_ascii_lowercase();
                                        let response = ui
                                            .add(
                                                egui::DragValue::new(&mut amount)
                                                    .prefix(format!("{label} "))
                                                    .range(0..=u16::MAX)
                                                    .speed(1.0),
                                            )
                                            .on_hover_text(format!(
                                                "the research's {label} cost (2036 {field}, \
                                                 paid as good {good})"
                                            ));
                                        if response.changed() {
                                            if let Ok(amount) = u16::try_from(amount) {
                                                *edit = Some(Edit::UpgradeCost(
                                                    product.id, column, amount,
                                                ));
                                            }
                                        }
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    let mut time = super::u32_field(
                                        doc,
                                        buildtree::UPGRADES,
                                        product.id,
                                        "ProductionTime",
                                    );
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut time)
                                                .suffix(" ms")
                                                .range(0..=u32::MAX)
                                                .speed(100.0),
                                        )
                                        .on_hover_text(format!(
                                            "the research's time in ms: {} ticks ({} s) in the \
                                             game (RTS-01: ticks = ms * 10 / 1000)",
                                            time / 100,
                                            time / 1000
                                        ))
                                        .changed()
                                    {
                                        *edit = Some(Edit::UpgradeTime(product.id, time));
                                    }
                                    let mut mesh = doc
                                        .value_of(
                                            buildtree::UPGRADES,
                                            i64::from(product.id),
                                            "MeshName",
                                        )
                                        .and_then(|v| v.as_str().map(str::to_owned))
                                        .unwrap_or_default();
                                    let response = ui.add(
                                        crate::ui::widgets::line_edit(&mut mesh)
                                            .desired_width(180.0)
                                            .hint_text("icon mesh name"),
                                    );
                                    let entered = response.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                    if response.changed() || entered {
                                        *edit = Some(Edit::UpgradeIcon(
                                            product.id,
                                            mesh.trim().to_string(),
                                        ));
                                    }
                                    if ui
                                        .small_button(Icon::Trash.glyph().to_string())
                                        .on_hover_text(
                                            "delete the research: its 2036 row and its 2035 \
                                             engine-extension row (one step; Ctrl+Z brings it back)",
                                        )
                                        .clicked()
                                    {
                                        delete_upgrade = Some(product.id);
                                    }
                                });
                            });
                        }
                    }
                    if let Some((id, is_unit)) = remove {
                        *edit = Some(if is_unit {
                            Edit::RemoveUnit(node.building, id)
                        } else {
                            Edit::DetachUpgrade(id)
                        });
                    }
                    if let Some(upgrade) = delete_upgrade {
                        *edit = Some(Edit::DeleteUpgrade(upgrade));
                    }
                    let mut pick_unit: Option<u16> = None;
                    egui::ComboBox::from_id_salt(("tech_add_unit", node.building))
                        .selected_text(format!("{}  Produce a unit", Icon::Plus.glyph()))
                        .width(ui.available_width().max(100.0))
                        .show_ui(ui, |ui| {
                            for (id, name) in &graph.units {
                                if node.products.iter().any(|product| {
                                    product.kind == ProductKind::ArmyUnit && product.id == *id
                                }) {
                                    continue;
                                }
                                if ui.button(format!("{name} (#{id})")).clicked() {
                                    pick_unit = Some(*id);
                                    ui.close();
                                }
                            }
                        });
                    if let Some(unit) = pick_unit {
                        *edit = Some(Edit::AddUnit(node.building, unit));
                    }
                    // Add research from the game's library: a shipped research row copied onto
                    // this building with its costs, time, icon and name.
                    let mut pick_upgrade: Option<u16> = None;
                    egui::ComboBox::from_id_salt(("tech_add_upgrade", node.building))
                        .selected_text(format!("{}  Add research", Icon::Plus.glyph()))
                        .width(ui.available_width().max(100.0))
                        .show_ui(ui, |ui| {
                            let mut listed = 0usize;
                            for key in doc.keys(crate::dbedit::buildtree::UPGRADES) {
                                let Ok(id) = u16::try_from(key) else {
                                    continue;
                                };
                                let owner = doc
                                    .value_of(crate::dbedit::buildtree::UPGRADES, key, "BuildingID")
                                    .and_then(|v| v.as_i64())
                                    .and_then(|b| {
                                        doc.value_of(
                                            crate::dbedit::buildtree::BUILDINGS,
                                            b,
                                            "RaceID",
                                        )
                                        .and_then(|r| r.as_i64())
                                    });
                                if owner == Some(i64::from(graph.race)) {
                                    continue;
                                }
                                let name =
                                    doc.display_name(crate::dbedit::buildtree::UPGRADES, key);
                                let label = if name.trim().is_empty() {
                                    format!("#{id}")
                                } else {
                                    format!("{} (#{id})", name.trim())
                                };
                                if ui.button(label).clicked() {
                                    pick_upgrade = Some(id);
                                    ui.close();
                                }
                                listed += 1;
                                if listed >= 32 {
                                    break;
                                }
                            }
                        });
                    if let Some(source) = pick_upgrade {
                        *edit = Some(Edit::AddUpgrade(node.building, source));
                    }

                    ui.add_space(style::SPACE_2);
                    if widgets::button(
                ui,
                ButtonKind::Danger,
                Some(Icon::Trash),
                "Remove building",
                true,
                "delete this building row; the rows that require it are reported by the checklist",
            )
            .clicked()
            {
                *edit = Some(Edit::RemoveBuilding(node.building));
            }
                    ui.add_space(style::SPACE_2);
                    issues_block(ui, graph, state);
                });
        },
    );
}

/// The problems of the shown race, each with a Show button.
fn issues_block(ui: &mut egui::Ui, graph: &TechGraph, state: &mut TechState) {
    let theme = style::theme(ui.ctx());
    section(ui, "Checks");
    if graph.issues.is_empty() {
        ui.horizontal_wrapped(|ui| {
            badge(ui, BadgeTone::Ok, "loop-free");
            ui.label(
                egui::RichText::new("reachable from the headquarters or a start root")
                    .small()
                    .color(theme.mute),
            );
        });
        return;
    }
    for issue in &graph.issues {
        let (tone, word) = match issue.kind {
            IssueKind::Loop => (BadgeTone::Error, "loop"),
            IssueKind::MissingRequirement => (BadgeTone::Error, "missing requirement"),
            IssueKind::Unreachable => (BadgeTone::Warn, "unreachable"),
        };
        ui.horizontal_wrapped(|ui| {
            badge(ui, tone, word);
            ui.label(egui::RichText::new(&issue.message).small().color(theme.dim));
            if ui.small_button("Show").clicked() {
                state.selected = issue.buildings.first().copied();
            }
        });
    }
}

/// A small uppercase section caption with a rule after it.
fn section(ui: &mut egui::Ui, title: &str) {
    let theme = style::theme(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(title.to_uppercase())
                .small()
                .strong()
                .color(theme.mute),
        );
        let width = ui.available_width().max(0.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
        ui.painter().hline(
            rect.x_range(),
            rect.center().y,
            Stroke::new(1.0, theme.line),
        );
    });
}

/// The good's name (2044), or its number.
fn good_name(doc: &TableDoc, good: u8) -> String {
    if good == 0 {
        return "(none)".to_string();
    }
    let name = doc.display_name(buildtree::GOODS, i64::from(good));
    if name.is_empty() {
        format!("good {good}")
    } else {
        name
    }
}

/// The prerequisite as the game's data holds it: its id and a display label for the "was" line.
fn baseline_requires(doc: &TableDoc, graph: &TechGraph, building: u16) -> Option<(u16, String)> {
    let id = baseline_u16(doc, building, "DependentBuildingID")?;
    if id == 0 {
        return Some((0, "(nothing)".to_string()));
    }
    let name = graph
        .node(id)
        .map(|node| node.name.clone())
        .unwrap_or_else(|| format!("#{id}"));
    Some((id, format!("{name} (#{id})")))
}

/// A changed value's original, on its own line under the field with a Reset button: the property
/// row's value widget keeps the whole field, so no hint is painted over the value.
fn reset_hint(ui: &mut egui::Ui, text: &str, tooltip: &str) -> bool {
    let theme = style::theme(ui.ctx());
    let mut reset = false;
    ui.horizontal(|ui| {
        ui.add_space(style::SPACE_2);
        ui.label(egui::RichText::new(text).small().color(theme.mute));
        if ui
            .small_button(format!("{}  reset", Icon::Undo.glyph()))
            .on_hover_text(tooltip)
            .clicked()
        {
            reset = true;
        }
    });
    reset
}

/// One `2029` field of a building as the game's data holds it (the property rows' "was").
fn baseline_u16(doc: &TableDoc, building: u16, field: &str) -> Option<u16> {
    doc.baseline()
        .table(buildtree::BUILDINGS)?
        .iter()
        .find(|record| record.u16("BuildingID") == Some(building))?
        .u16(field)
}

/// Apply the frame's one edit.
fn apply(doc: &mut TableDoc, edit: Edit, state: &mut TechState, race: u8) -> Result<(), String> {
    // The Factions editor's step in the project History (UX-06): the building the author changed,
    // in words, rather than the table document's default "costs: 1 row, 1 value".
    let step =
        crate::ui::history::Step::new(crate::ui::history::Owner::Faction, edit.step_name(doc));
    doc.as_step(step, |doc| match edit {
        Edit::Requires(building, requires) => buildtree::set_requires(doc, building, requires),
        Edit::Life(building, life) => buildtree::set_life(doc, building, life),
        Edit::Cost(building, index, amount) => buildtree::set_cost(doc, building, index, amount),
        Edit::AddCost(building) => buildtree::add_cost(doc, building, 1, 0),
        Edit::RemoveCost(building, index) => buildtree::remove_cost(doc, building, index),
        Edit::AddUnit(building, unit) => buildtree::add_unit_product(doc, unit, building),
        Edit::RemoveUnit(building, unit) => buildtree::remove_unit_product(doc, unit, building),
        Edit::DetachUpgrade(upgrade) => doc
            .set_field(
                buildtree::UPGRADES,
                i64::from(upgrade),
                "BuildingID",
                0u16.into(),
            )
            .map_err(|e| e.to_string()),
        Edit::UpgradeCost(upgrade, good, amount) => {
            let field = super::column_field(good);
            doc.set_field(
                buildtree::UPGRADES,
                i64::from(upgrade),
                field,
                amount.into(),
            )
            .map_err(|e| e.to_string())
        }
        Edit::UpgradeTime(upgrade, time) => doc
            .set_field(
                buildtree::UPGRADES,
                i64::from(upgrade),
                "ProductionTime",
                time.into(),
            )
            .map_err(|e| e.to_string()),
        Edit::UpgradeIcon(upgrade, mesh) => doc
            .set_field(
                buildtree::UPGRADES,
                i64::from(upgrade),
                "MeshName",
                Value::String(mesh),
            )
            .map_err(|e| e.to_string()),
        Edit::DeleteUpgrade(upgrade) => {
            doc.remove_row(buildtree::UPGRADES, i64::from(upgrade))
                .map_err(|e| e.to_string())?;
            if doc.row_exists(UPGRADE_EXTENSION, i64::from(upgrade)) {
                doc.remove_row(UPGRADE_EXTENSION, i64::from(upgrade))
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        Edit::AddUpgrade(building, source) => {
            super::super::wizard::add_upgrade_from(doc, race, building, source).map(|_| ())
        }
        Edit::AddBuilding(race) => {
            let id = buildtree::add_building(doc, race)?;
            state.selected = Some(id);
            state.graph.fitted = None;
            Ok(())
        }
        Edit::RemoveBuilding(building) => {
            doc.remove_row(buildtree::BUILDINGS, i64::from(building))
                .map_err(|e| e.to_string())?;
            if state.selected == Some(building) {
                state.selected = None;
            }
            Ok(())
        }
        Edit::Model(_, _) => Ok(()),
    })
}

/// The bezier as the line segments the painter draws (a sampled cubic).
fn cubic_points(from: Pos2, c1: Pos2, c2: Pos2, to: Pos2) -> Vec<Pos2> {
    let steps = 24;
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let a = from.lerp(c1, t);
            let b = c1.lerp(c2, t);
            let c = c2.lerp(to, t);
            let a_b = a.lerp(b, t);
            let b_c = b.lerp(c, t);
            a_b.lerp(b_c, t)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::dbedit::model::testutil::*;
    use sf_data::Database;

    #[test]
    fn the_bezier_passes_through_its_ends() {
        let points = cubic_points(
            Pos2::ZERO,
            Pos2::new(0.0, 50.0),
            Pos2::new(100.0, 50.0),
            Pos2::new(100.0, 0.0),
        );
        assert_eq!(points.first(), Some(&Pos2::ZERO));
        assert_eq!(points.last(), Some(&Pos2::new(100.0, 0.0)));
        assert_eq!(points.len(), 25);
    }

    #[test]
    fn a_cost_line_names_the_goods() {
        let db = Database::parse(&cff(&[(2029, 4, Vec::new())])).unwrap();
        let doc = TableDoc::new(db);
        assert_eq!(
            costs_text(
                &doc,
                &[
                    buildtree::Cost {
                        good: 1,
                        amount: 40
                    },
                    buildtree::Cost {
                        good: 2,
                        amount: 30
                    }
                ]
            ),
            "good 1 40 · good 2 30"
        );
        assert_eq!(costs_text(&doc, &[]), "no cost");
    }

    /// A research row's cost, time and icon are editable in the inspector and the row (with its
    /// engine-extension row) can be deleted (the faction-editor gaps). The row here is a mod's
    /// own (added) row: what `Add research` copies — a shipped row's deletion stages the overlay
    /// removal the same way.
    #[test]
    fn a_research_rows_cost_time_icon_and_delete_apply() {
        let mut r = vec![0u8; 90];
        r[0..2].copy_from_slice(&7u16.to_le_bytes()); // UpgradeID
        let mut e = vec![0u8; 4];
        e[0..2].copy_from_slice(&7u16.to_le_bytes()); // UpgradeID
        e[2..4].copy_from_slice(&7u16.to_le_bytes()); // EngineUpgrade
        let mut doc = TableDoc::new(Database::parse(&cff(&[(2036, 3, r), (2035, 3, e)])).unwrap());
        let mut state = TechState::default();
        super::apply(&mut doc, Edit::UpgradeCost(7, 1, 40), &mut state, 1).unwrap();
        assert_eq!(
            doc.value_of(buildtree::UPGRADES, 7, "ResWood")
                .and_then(|v| v.as_i64()),
            Some(40)
        );
        super::apply(&mut doc, Edit::UpgradeTime(7, 15_000), &mut state, 1).unwrap();
        assert_eq!(
            doc.value_of(buildtree::UPGRADES, 7, "ProductionTime")
                .and_then(|v| v.as_u64()),
            Some(15_000)
        );
        super::apply(
            &mut doc,
            Edit::UpgradeIcon(7, "ui_spellicon_x".into()),
            &mut state,
            1,
        )
        .unwrap();
        assert_eq!(
            doc.value_of(buildtree::UPGRADES, 7, "MeshName")
                .and_then(|v| v.as_str().map(str::to_owned)),
            Some("ui_spellicon_x".to_string())
        );
        // A copy is really dropped: add the row again as the mod's own (no baseline behind it),
        // delete it, and it is gone with its extension row.
        let mut added = crate::dbedit::model::DocEdits::default();
        added.row_sets.insert(
            (buildtree::UPGRADES, 8),
            vec![{
                let mut row = crate::dbedit::model::FieldEdits::new();
                row.insert("UpgradeID".to_string(), serde_json::json!(8));
                row
            }],
        );
        added.row_sets.insert(
            (UPGRADE_EXTENSION, 8),
            vec![{
                let mut row = crate::dbedit::model::FieldEdits::new();
                row.insert("UpgradeID".to_string(), serde_json::json!(8));
                row.insert("EngineUpgrade".to_string(), serde_json::json!(8));
                row
            }],
        );
        doc.merge_doc_edits(&added).unwrap();
        assert!(doc.row_exists(buildtree::UPGRADES, 8));
        super::apply(&mut doc, Edit::DeleteUpgrade(8), &mut state, 1).unwrap();
        assert!(!doc.row_exists(buildtree::UPGRADES, 8));
        assert!(!doc.row_exists(UPGRADE_EXTENSION, 8));
    }
}
