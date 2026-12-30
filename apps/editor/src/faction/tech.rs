// SPDX-License-Identifier: GPL-3.0-or-later
//! The faction tech graph (UX-12): a race's buildings as one graph, its prerequisites as edges,
//! the node inspector's facts and the loop and unreachable checks.
//!
//! The graph is a **view of the faction model** ([`crate::faction::Faction`]) over the real
//! tables, not a second model: a node is a `2029` building with its `2031` costs and its `2001` /
//! `2036` products, and an edge is its one `DependentBuildingID` prerequisite (RTS-01-10/-37).
//! Every edit goes through [`TableDoc`], so it is an ordinary overlay change like the same edit
//! in the row list. [`TechGraph::from_faction`] is the one analysis of the tree: the completeness
//! checklist's reachability rule ([`crate::faction::rules`]) and the canvas both read it.
//!
//! * [`layout`] — the dragged node positions (a project fact, never game data);
//! * [`view`] — the egui canvas and the node inspector.
//!
//! The graph state ([`GraphState`]) and the auto layout are shared with the old Buildings panel's
//! canvas (`crate::dbedit::racetree`), which imports them from here.

#![allow(dead_code)] // The faction editor's later tabs consume the rest of the kit.

pub mod layout;
pub mod view;

use crate::catalog::icons::IconCache;
use crate::catalog::IconSpec;
use crate::dbedit::buildtree::{self, BuildNode, ProductKind};
use crate::dbedit::model::TableDoc;
use crate::faction::model::{Faction, BUILDINGS, BUILDING_EXTENSION};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// One node on the canvas: the size of a box, in graph coordinates.
pub const NODE_SIZE: [f32; 2] = [210.0, 136.0];
/// The gaps between two neighbouring boxes (auto layout).
pub const GAP: [f32; 2] = [36.0, 46.0];
/// The zoom limits.
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.35..=2.5;

/// A drag in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Drag {
    /// The background pans.
    Pan(egui::Vec2),
    /// A node moves; its building id and the pointer offset inside it.
    Node(u16, egui::Vec2),
    /// A requirement edge is being rewired: from the building whose prerequisite changes to the
    /// pointer.
    Edge(u16),
}

/// The graph panel's own state (positions, camera, icons).
#[derive(Default)]
pub struct GraphState {
    pub(crate) layouts: layout::TreeLayouts,
    /// World point at the canvas's top-left corner, in graph coordinates.
    pub(crate) pan: Option<egui::Vec2>,
    pub(crate) zoom: f32,
    pub(crate) drag: Option<Drag>,
    /// The race the camera was fitted for (`None` = fit on the next frame).
    pub(crate) fitted: Option<u8>,
    /// The next fit shows the whole tree (the Fit button) instead of the readable top-left.
    pub(crate) fit_all: bool,
    /// A building the next frame brings into view (the one just added).
    pub(crate) reveal: Option<u16>,
    /// The icons of the buildings, decoded off the frame from the install's art.
    icons: IconCache,
    /// The install the icon cache was opened over (`None` until the first frame with one).
    icons_install: Option<PathBuf>,
    /// The plan picture of each building, rebuilt when the document changes.
    icon_specs: BTreeMap<u16, IconSpec>,
    /// The document revision the specs were built from.
    icon_revision: u64,
}

impl GraphState {
    /// The icon texture of a building, requesting its art if unknown (the catalogue's decode
    /// path: `catalog::icons`). `install` is the folder the document was loaded from.
    pub(crate) fn icon(
        &mut self,
        ctx: &egui::Context,
        install: &std::path::Path,
        doc: &TableDoc,
        building: u16,
        revision: u64,
    ) -> Option<egui::TextureHandle> {
        if self.icons_install.as_deref() != Some(install) {
            self.icons = IconCache::new(Some(install.to_path_buf()));
            self.icons_install = Some(install.to_path_buf());
            self.icon_revision = 0;
        }
        if self.icon_revision != revision {
            self.icon_specs = plan_pictures(doc);
            self.icon_revision = revision;
        }
        let spec = self.icon_specs.get(&building)?.clone();
        if spec.is_empty() {
            return None;
        }
        self.icons.request(&spec);
        self.icons.poll(ctx);
        let texture = self.icons.texture(&spec).cloned();
        // A decode that finishes after the last input must still be drawn: ask for another frame
        // while this icon is pending. It stops once the worker has answered (a picture, or "the
        // install has none"); a building without art returned above and never asks.
        if texture.is_none() && !self.icons.has_answer(&spec) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        texture
    }

    /// The zoom, at least the default.
    pub(crate) fn zoom(&self) -> f32 {
        if self.zoom <= 0.0 {
            1.0
        } else {
            self.zoom
        }
    }
}

/// The plan picture of every building (2003 items of type 7/9 name the 2012 layers the map's
/// building plan shows; the catalogue's own lookup, `catalog::kinds::plan_pictures`). A building
/// the project added, or one without a picture of its own, shows the picture of the building it
/// plays (2033 `EngineBuilding`, FACTION-01): the one it was copied from.
fn plan_pictures(doc: &TableDoc) -> BTreeMap<u16, IconSpec> {
    let shipped = crate::catalog::kinds::plan_pictures(doc.baseline()).buildings;
    let mut out = BTreeMap::new();
    for key in doc.keys(BUILDINGS) {
        let Ok(building) = u16::try_from(key) else {
            continue;
        };
        // A stale plan row can name an id the shipped building table does not hold; a project's
        // new building at that id must not wear that picture.
        let own = doc
            .has_baseline_row(BUILDINGS, key)
            .then(|| shipped.get(&building))
            .flatten();
        let played = || {
            doc.value_of(BUILDING_EXTENSION, key, "EngineBuilding")
                .and_then(|v| v.as_u64())
                .and_then(|v| u16::try_from(v).ok())
                .and_then(|engine| shipped.get(&engine))
        };
        if let Some(icon) = own.or_else(played) {
            out.insert(building, icon.clone());
        }
    }
    out
}

/// The auto layout: layered top-down by prerequisite depth, siblings ordered after their
/// parents so the edges cross as little as they can. A dragged position (the project's) wins
/// over the auto position.
pub(crate) fn positions(
    tree: &buildtree::RaceTree,
    layouts: &layout::TreeLayouts,
) -> BTreeMap<u16, [f32; 2]> {
    // The members of each depth row, in building id order to start.
    let layer_count = tree
        .nodes
        .iter()
        .map(|n| n.depth)
        .max()
        .map_or(1, |d| d + 1);
    let mut layers: Vec<Vec<u16>> = vec![Vec::new(); layer_count];
    for node in &tree.nodes {
        if let Some(layer) = layers.get_mut(node.depth) {
            layer.push(node.building);
        }
    }
    let parent_of: BTreeMap<u16, u16> = tree
        .nodes
        .iter()
        .filter(|n| n.requires != 0)
        .map(|n| (n.building, n.requires))
        .collect();
    // Two passes: siblings stand in their parents' order (stable, so ties keep the id order).
    for _ in 0..2 {
        let mut ordered: Vec<Vec<u16>> = Vec::with_capacity(layers.len());
        for (depth, layer) in layers.iter().enumerate() {
            let rank = |building: u16| -> usize {
                parent_of
                    .get(&building)
                    .and_then(|p| {
                        layers
                            .get(depth.saturating_sub(1))
                            .and_then(|prev| prev.iter().position(|b| b == p))
                    })
                    .unwrap_or(usize::MAX)
            };
            let mut keyed: Vec<(usize, u16)> = layer.iter().map(|&b| (rank(b), b)).collect();
            keyed.sort_by_key(|(r, _)| *r);
            ordered.push(keyed.into_iter().map(|(_, b)| b).collect());
        }
        layers = ordered;
    }
    let mut out = BTreeMap::new();
    for (depth, layer) in layers.iter().enumerate() {
        for (order, building) in layer.iter().enumerate() {
            out.insert(
                *building,
                [
                    order as f32 * (NODE_SIZE[0] + GAP[0]),
                    depth as f32 * (NODE_SIZE[1] + GAP[1]),
                ],
            );
        }
    }
    // The author's dragged positions win.
    for (building, at) in layouts
        .races
        .get(&tree.race)
        .map(|r| r.positions.iter())
        .into_iter()
        .flatten()
    {
        out.insert(*building, *at);
    }
    out
}

/// The bounding box of a set of positions (`None` when empty).
pub(crate) fn bounds(positions: &BTreeMap<u16, [f32; 2]>) -> Option<egui::Rect> {
    let mut rect: Option<egui::Rect> = None;
    for &[x, y] in positions.values() {
        let node = egui::Rect::from_min_size(
            egui::Pos2::new(x, y),
            egui::vec2(NODE_SIZE[0], NODE_SIZE[1]),
        );
        rect = Some(match rect {
            Some(r) => r.union(node),
            None => node,
        });
    }
    rect
}

/// What a tech graph problem is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueKind {
    /// A prerequisite chain loops (the engine would never offer the plan).
    Loop,
    /// A prerequisite names a row that is not a building of this race.
    MissingRequirement,
    /// A building cannot be reached from the headquarters or a start root.
    Unreachable,
}

/// One problem the graph found, with the buildings it concerns (the canvas lights them and the
/// checklist names them).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TechIssue {
    pub kind: IssueKind,
    pub buildings: Vec<u16>,
    pub message: String,
}

/// One race's build tree as the tech graph reads it.
///
/// `tree` is the same [`buildtree::RaceTree`] the row list and the old Buildings canvas draw;
/// `issues` is the loop / missing-prerequisite / unreachable analysis the checklist rule uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TechGraph {
    pub race: u8,
    pub name: String,
    /// Root first, then by depth, then by building id (`buildtree::place_depths`).
    pub tree: buildtree::RaceTree,
    /// One line per prerequisite a chain could not place (a dangling id, another race's row).
    pub notes: Vec<String>,
    /// The race's headquarters, with the size the engine names them by. A start root.
    pub headquarters: Vec<(u16, &'static str)>,
    /// The buildings available from the start: the headquarters and every depth-zero row.
    pub roots: Vec<u16>,
    /// The race's units (2024), for the inspector's "produce a unit" picker.
    pub units: Vec<(u16, String)>,
    pub issues: Vec<TechIssue>,
}

impl TechGraph {
    /// Read one race from the effective document through the faction model.
    pub fn load(doc: &TableDoc, race: u8) -> Result<TechGraph, String> {
        let faction = Faction::load(doc, race)?;
        Ok(TechGraph::from_faction(&faction, doc))
    }

    /// The graph of an already loaded faction. The structure (membership, prerequisites, costs)
    /// is the faction model's; the products' prices and times come from the tables the model
    /// points at (2028, 2036, 2005).
    pub fn from_faction(faction: &Faction, doc: &TableDoc) -> TechGraph {
        let mut nodes: Vec<BuildNode> = faction
            .buildings
            .iter()
            .map(|building| {
                let products = building
                    .units
                    .iter()
                    .map(|unit| buildtree::product_of_unit(doc, *unit))
                    .chain(
                        building
                            .upgrades
                            .iter()
                            .map(|upgrade| buildtree::product_of_upgrade(doc, *upgrade)),
                    )
                    .collect();
                BuildNode {
                    building: building.id,
                    name: building.name.clone(),
                    race: faction.race,
                    requires: building.requires,
                    requires_name: if building.requires == 0 {
                        String::new()
                    } else {
                        doc.display_name(buildtree::BUILDINGS, i64::from(building.requires))
                    },
                    costs: building.costs.clone(),
                    work: buildtree::build_work(&building.costs),
                    life: u16_field(doc, buildtree::BUILDINGS, building.id, "LifePoints"),
                    max_workers: u8_field(doc, buildtree::BUILDINGS, building.id, "MaxWorkers"),
                    worker_places: u8_field(doc, buildtree::BUILDINGS, building.id, "WorkerPlaces"),
                    products,
                    depth: 0,
                    cycle: false,
                }
            })
            .collect();
        let mut notes = Vec::new();
        buildtree::place_depths(&mut nodes, faction.race, &mut notes);

        let headquarters: Vec<(u16, &'static str)> = faction
            .headquarters
            .map(|(small, medium, large)| {
                [(small, "small"), (medium, "medium"), (large, "large")]
                    .into_iter()
                    .filter(|(id, _)| *id != 0)
                    .map(|(id, size)| (u16::from(id), size))
                    .collect()
            })
            .unwrap_or_default();

        let ids: BTreeSet<u16> = nodes.iter().map(|node| node.building).collect();
        let mut roots: BTreeSet<u16> = headquarters
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| ids.contains(id))
            .collect();
        // Root plans are available from the start board without an HQ (RTS-01-17); the shipped
        // races deliberately keep towers, stores and economy huts at depth zero.
        roots.extend(
            nodes
                .iter()
                .filter(|node| node.requires == 0)
                .map(|node| node.building),
        );

        let requires_of: BTreeMap<u16, u16> = nodes
            .iter()
            .map(|node| (node.building, node.requires))
            .collect();
        let mut children: BTreeMap<u16, Vec<u16>> = BTreeMap::new();
        for node in &nodes {
            if node.requires != 0 {
                children
                    .entry(node.requires)
                    .or_default()
                    .push(node.building);
            }
        }
        let mut seen = roots.clone();
        let mut queue: Vec<u16> = roots.iter().copied().collect();
        while let Some(id) = queue.pop() {
            if let Some(next) = children.get(&id) {
                for child in next {
                    if seen.insert(*child) {
                        queue.push(*child);
                    }
                }
            }
        }

        let loops = loop_members(&nodes);
        let loop_set: BTreeSet<u16> = loops.iter().copied().collect();
        let missing: Vec<(u16, u16)> = nodes
            .iter()
            .filter(|node| node.requires != 0 && !ids.contains(&node.requires))
            .map(|node| (node.building, node.requires))
            .collect();
        let unreachable: Vec<u16> = nodes
            .iter()
            .map(|node| node.building)
            .filter(|id| !seen.contains(id))
            .filter(|id| !loop_set.contains(id))
            .filter(|id| !chain_broken(*id, &requires_of, &ids))
            .collect();

        let mut issues = Vec::new();
        if !loops.is_empty() {
            issues.push(TechIssue {
                kind: IssueKind::Loop,
                buildings: loops.clone(),
                message: format!("prerequisite loop: {}", names(&nodes, &loops)),
            });
        }
        if !missing.is_empty() {
            let listed: Vec<u16> = missing.iter().map(|(building, _)| *building).collect();
            let message = match missing.as_slice() {
                [(building, required)] => format!(
                    "{} needs #{required}, which is not a building of this race",
                    name_of(&nodes, *building)
                ),
                _ => format!(
                    "{} buildings need a prerequisite the race does not own: {}",
                    missing.len(),
                    names(&nodes, &listed)
                ),
            };
            issues.push(TechIssue {
                kind: IssueKind::MissingRequirement,
                buildings: listed,
                message,
            });
        }
        if !unreachable.is_empty() {
            issues.push(TechIssue {
                kind: IssueKind::Unreachable,
                buildings: unreachable.clone(),
                message: format!(
                    "{} not reachable from the headquarters: {}",
                    if unreachable.len() == 1 {
                        "one building is"
                    } else {
                        "buildings are"
                    },
                    names(&nodes, &unreachable)
                ),
            });
        }

        TechGraph {
            race: faction.race,
            name: faction.name.clone(),
            tree: buildtree::RaceTree {
                race: faction.race,
                name: faction.name.clone(),
                nodes,
            },
            notes,
            headquarters,
            roots: roots.into_iter().collect(),
            units: faction
                .units
                .iter()
                .map(|unit| (unit.id, unit.name.clone()))
                .collect(),
            issues,
        }
    }

    /// The node of one building.
    pub fn node(&self, building: u16) -> Option<&BuildNode> {
        self.tree
            .nodes
            .iter()
            .find(|node| node.building == building)
    }

    /// Whether the graph has no loop, no missing prerequisite and no unreachable building.
    pub fn is_loop_free(&self) -> bool {
        self.issues.is_empty()
    }

    /// The checklist's line: one sentence when clean, the problems otherwise.
    pub fn summary(&self) -> String {
        if self.issues.is_empty() {
            return "Every building is reachable from the headquarters or a start root".to_string();
        }
        self.issues
            .iter()
            .map(|issue| issue.message.as_str())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// The first building a Fix button should show (the first problem's first node).
    pub fn first_failing(&self) -> Option<u16> {
        self.issues
            .first()
            .and_then(|issue| issue.buildings.first().copied())
            .or_else(|| self.tree.nodes.first().map(|node| node.building))
    }

    /// What a building is in the mockup's terms: its headquarters size, else a start building or
    /// a gated one. The engine's own workplace trades are not in the tables yet
    /// (`docs/spec/EDITOR-FACTION.md`, resource-role limitation), so the role names only what
    /// the data says.
    pub fn role(&self, building: u16) -> String {
        if let Some((_, size)) = self.headquarters.iter().find(|(id, _)| *id == building) {
            return format!("Headquarters ({size})");
        }
        match self.node(building) {
            Some(node) if node.requires == 0 => "Start building".to_string(),
            Some(_) => "Gated building".to_string(),
            None => "Unknown building".to_string(),
        }
    }

    /// The node's second line: its role and the data it produces.
    pub fn subtitle(&self, node: &BuildNode) -> String {
        let mut parts = vec![self.role(node.building)];
        if node.worker_places > 0 {
            parts.push(format!(
                "{} worker place{}",
                node.worker_places,
                if node.worker_places == 1 { "" } else { "s" }
            ));
        }
        let units = node
            .products
            .iter()
            .filter(|product| product.kind == ProductKind::ArmyUnit)
            .count();
        if units > 0 {
            parts.push(format!(
                "trains {units} unit{}",
                if units == 1 { "" } else { "s" }
            ));
        }
        let research = node
            .products
            .iter()
            .filter(|product| product.kind == ProductKind::Upgrade)
            .count();
        if research > 0 {
            parts.push(format!("{research} research"));
        }
        parts.join(" · ")
    }

    /// The problems of one building (for the node's warning line and the inspector).
    pub fn issues_of(&self, building: u16) -> Vec<&TechIssue> {
        self.issues
            .iter()
            .filter(|issue| issue.buildings.contains(&building))
            .collect()
    }
}

/// The members of every prerequisite cycle, in building id order.
fn loop_members(nodes: &[BuildNode]) -> Vec<u16> {
    let requires_of: BTreeMap<u16, u16> = nodes
        .iter()
        .map(|node| (node.building, node.requires))
        .collect();
    let mut members: BTreeSet<u16> = BTreeSet::new();
    for start in requires_of.keys() {
        let mut path: Vec<u16> = Vec::new();
        let mut at = *start;
        while at != 0 {
            if let Some(position) = path.iter().position(|id| *id == at) {
                members.extend(path.get(position..).unwrap_or_default().iter().copied());
                break;
            }
            path.push(at);
            match requires_of.get(&at) {
                Some(next) => at = *next,
                None => break,
            }
        }
    }
    members.into_iter().collect()
}

/// Whether a building's prerequisite chain names a row that is not in this race's kit. A cycle
/// is not "broken" here; the loop check reports it.
fn chain_broken(building: u16, requires_of: &BTreeMap<u16, u16>, ids: &BTreeSet<u16>) -> bool {
    let mut visited: BTreeSet<u16> = BTreeSet::new();
    let mut at = building;
    while at != 0 {
        if !visited.insert(at) {
            return false;
        }
        let Some(required) = requires_of.get(&at).copied() else {
            return true;
        };
        if required != 0 && !ids.contains(&required) {
            return true;
        }
        at = required;
    }
    false
}

/// A building's display name for a message.
fn name_of(nodes: &[BuildNode], building: u16) -> String {
    nodes
        .iter()
        .find(|node| node.building == building)
        .map_or_else(|| format!("#{building}"), |node| node.name.clone())
}

/// The names of a set of buildings, at most four then "…".
fn names(nodes: &[BuildNode], buildings: &[u16]) -> String {
    let shown: Vec<String> = buildings
        .iter()
        .take(4)
        .map(|building| name_of(nodes, *building))
        .collect();
    let rest = buildings.len().saturating_sub(shown.len());
    if rest > 0 {
        format!("{} … and {rest} more", shown.join(", "))
    } else {
        shown.join(", ")
    }
}

fn u16_field(doc: &TableDoc, chunk: u16, key: u16, field: &str) -> u16 {
    doc.value_of(chunk, i64::from(key), field)
        .and_then(|value| value.as_i64())
        .and_then(|value| u16::try_from(value).ok())
        .unwrap_or(0)
}

/// The research row's `ProductionTime` (a u32 column).
pub(super) fn u32_field(doc: &TableDoc, chunk: u16, key: u16, field: &str) -> u32 {
    doc.value_of(chunk, i64::from(key), field)
        .and_then(|value| value.as_u64())
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(0)
}

/// A research cost column's field name by its column number (1..=7 in record order, not a good
/// id; RTS-01-47 names the good each column is paid as, `buildtree::UPGRADE_COST_COLUMNS`).
pub(super) fn column_field(column: u8) -> &'static str {
    match column {
        1 => "ResWood",
        2 => "ResStone",
        3 => "ResIron",
        4 => "ResLenya",
        5 => "ResAria",
        6 => "ResMithril",
        _ => "ResFood",
    }
}

fn u8_field(doc: &TableDoc, chunk: u16, key: u16, field: &str) -> u8 {
    doc.value_of(chunk, i64::from(key), field)
        .and_then(|value| value.as_i64())
        .and_then(|value| u8::try_from(value).ok())
        .unwrap_or(0)
}

/// Which body the section shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TechMode {
    /// The node graph on the canvas.
    #[default]
    Graph,
    /// The tree as an indented list.
    List,
}

/// The tech section's own state: the graph's camera and layout, the selected node and the
/// scripted step's picks.
#[derive(Default)]
pub struct TechState {
    pub graph: GraphState,
    /// The selected building id of the shown race.
    pub selected: Option<u16>,
    pub mode: TechMode,
    /// The race the selection and the camera belong to.
    pub race: Option<u8>,
    /// The width left of the inspector, which what stands under the graph keeps to.
    pub(crate) below_width: f32,
    /// Why the last edit was refused, shown under the header.
    pub notice: Option<(bool, String)>,
    /// A scripted scroll for the inspector's next frame (`faction:scroll=N`), consumed once.
    pub pending_scroll: Option<f32>,
    /// The graph for `(race, document revision)`, so a redraw does not rescan the tables.
    cache: Option<(u8, u64, std::rc::Rc<TechGraph>)>,
    /// The project folder the layout file lives in (`None` while no project is open).
    dir: Option<PathBuf>,
}

impl TechState {
    /// Point the layout at the project folder (a change reloads the dragged positions).
    pub fn set_dir(&mut self, dir: Option<&Path>) {
        if self.dir.as_deref() == dir {
            return;
        }
        self.dir = dir.map(Path::to_path_buf);
        self.graph.layouts.set_dir(dir);
    }

    /// A different race is shown: forget the old node and fit the new tree. The first race (no
    /// race known yet) keeps a node a scripted step selected before the first frame.
    pub fn show_race(&mut self, race: u8) {
        if self.race == Some(race) {
            return;
        }
        if self.race.is_some() {
            self.selected = None;
        }
        self.race = Some(race);
        self.graph.fitted = None;
    }

    /// The selection left the kit: drop it.
    pub fn keep_selection(&mut self, graph: &TechGraph) {
        if let Some(selected) = self.selected {
            if graph.node(selected).is_none() {
                self.selected = None;
            }
        }
    }

    /// A fresh document: forget the selection and the camera.
    pub fn reset(&mut self) {
        self.selected = None;
        self.race = None;
        self.notice = None;
        self.cache = None;
        self.graph.fitted = None;
        self.graph.fit_all = false;
        self.graph.pan = None;
    }

    /// The graph of the shown race, built once per document revision.
    pub fn tech_graph(
        &mut self,
        doc: &TableDoc,
        race: u8,
        revision: u64,
    ) -> Result<std::rc::Rc<TechGraph>, String> {
        if let Some((cached_race, cached_revision, graph)) = &self.cache {
            if *cached_race == race && *cached_revision == revision {
                return Ok(std::rc::Rc::clone(graph));
            }
        }
        let graph = std::rc::Rc::new(TechGraph::load(doc, race)?);
        self.cache = Some((race, revision, std::rc::Rc::clone(&graph)));
        Ok(graph)
    }

    /// The scripted `data:tech=…` step: `graph`, `list`, or a building id to select.
    pub fn apply_step(&mut self, value: &str) -> Result<(), String> {
        let value = value.trim();
        if value.eq_ignore_ascii_case("graph") {
            self.mode = TechMode::Graph;
            return Ok(());
        }
        if value.eq_ignore_ascii_case("list") {
            self.mode = TechMode::List;
            return Ok(());
        }
        if value.eq_ignore_ascii_case("fit") {
            self.graph.fit_all = true;
            self.graph.fitted = None;
            self.graph.pan = None;
            return Ok(());
        }
        let building: u16 = value.parse().map_err(|_| {
            format!("data:tech needs a building id, 'graph', 'list' or 'fit', not '{value}'")
        })?;
        self.selected = Some(building);
        self.mode = TechMode::Graph;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::super::model::{Building, Faction, StartKit};
    use super::super::rules::RuleSet;
    use super::*;
    use crate::dbedit::buildtree::Cost;
    use crate::dbedit::model::testutil::*;
    use crate::dbedit::model::TableDoc;
    use sf_data::Database;
    use std::path::Path;

    fn empty_doc() -> TableDoc {
        let db = Database::parse(&cff(&[(2029, 4, Vec::new())])).expect("fixture parses");
        TableDoc::new(db)
    }

    fn building(id: u16, requires: u16) -> Building {
        Building {
            id,
            name: format!("Building {id}"),
            requires,
            costs: vec![Cost {
                good: 1,
                amount: 10,
            }],
            upgrades: Vec::new(),
            units: Vec::new(),
            outline_rows: 0,
        }
    }

    fn faction(headquarters: Option<(u8, u8, u8)>, buildings: Vec<Building>) -> Faction {
        Faction {
            race: 7,
            faction: 28,
            name: "Ashen Kin".to_string(),
            name_text: 9000,
            source_race: None,
            ai: None,
            ai_error: None,
            rune_race: 7,
            worker_body: None,
            headquarters,
            monument: None,
            buildings,
            units: Vec::new(),
            worker_runes: Vec::new(),
            plans: Vec::new(),
            relations: Vec::new(),
            incoming_relations: Vec::new(),
            resources: Vec::new(),
            start: StartKit::default(),
        }
    }

    #[test]
    fn the_graph_takes_its_nodes_and_edges_from_the_faction_model() {
        let doc = empty_doc();
        let graph = TechGraph::from_faction(
            &faction(
                Some((1, 2, 3)),
                vec![
                    building(1, 0),
                    building(2, 1),
                    building(3, 2),
                    building(4, 0),
                ],
            ),
            &doc,
        );
        assert_eq!(graph.race, 7);
        assert_eq!(graph.name, "Ashen Kin");
        let ids: Vec<u16> = graph.tree.nodes.iter().map(|node| node.building).collect();
        assert_eq!(ids, vec![1, 4, 2, 3], "depth zero first, then the chain");
        let three = graph.node(3).unwrap();
        assert_eq!(three.requires, 2);
        assert_eq!(three.depth, 2);
        assert_eq!(three.work, 20, "twice the cost sum");
        assert_eq!(graph.role(1), "Headquarters (small)");
        assert_eq!(graph.role(2), "Headquarters (medium)");
        assert_eq!(graph.role(3), "Headquarters (large)");
        assert_eq!(graph.role(4), "Start building");
        assert!(graph.roots.contains(&1) && graph.roots.contains(&4));
        assert!(graph.is_loop_free(), "{:?}", graph.issues);
        assert!(graph.summary().contains("reachable"));
    }

    #[test]
    fn a_requirement_outside_the_kit_is_named_not_dropped() {
        let doc = empty_doc();
        let graph = TechGraph::from_faction(
            &faction(
                Some((1, 0, 0)),
                vec![
                    building(1, 0),
                    building(2, 99),
                    building(3, 2),
                    building(4, 2),
                ],
            ),
            &doc,
        );
        assert_eq!(graph.tree.nodes.len(), 4, "the row with a bad edge stays");
        assert_eq!(graph.issues.len(), 1);
        let issue = &graph.issues[0];
        assert_eq!(issue.kind, IssueKind::MissingRequirement);
        assert_eq!(issue.buildings, vec![2]);
        assert!(
            issue.message.contains("Building 2") && issue.message.contains("99"),
            "{}",
            issue.message
        );
        // 3 and 4 hang on 2, which is a depth-zero start root, so only the missing edge is
        // reported: a second "unreachable" line would describe the same fault twice.
        assert!(!issue.buildings.contains(&3));
        assert_eq!(graph.first_failing(), Some(2));
    }

    #[test]
    fn a_prerequisite_loop_is_found_wherever_it_starts() {
        let doc = empty_doc();
        let graph = TechGraph::from_faction(
            &faction(
                Some((1, 0, 0)),
                vec![
                    building(1, 0),
                    building(2, 1),
                    building(3, 4),
                    building(4, 3),
                    building(5, 1),
                ],
            ),
            &doc,
        );
        let issue = graph
            .issues
            .iter()
            .find(|issue| issue.kind == IssueKind::Loop)
            .expect("the 3 <-> 4 loop");
        assert_eq!(issue.buildings, vec![3, 4]);
        assert!(issue.message.contains("loop"), "{}", issue.message);
        assert!(!graph.is_loop_free());
        // The two loop members are not also counted as merely unreachable.
        assert!(!graph
            .issues
            .iter()
            .any(|issue| issue.kind == IssueKind::Unreachable && issue.buildings.contains(&3)));
    }

    #[test]
    fn a_building_under_a_loop_is_unreachable_and_named() {
        let doc = empty_doc();
        let graph = TechGraph::from_faction(
            &faction(
                Some((1, 0, 0)),
                vec![
                    building(1, 0),
                    building(3, 4),
                    building(4, 3),
                    building(5, 4),
                ],
            ),
            &doc,
        );
        // 3 and 4 loop; 5 depends on the loop and can never be reached from the headquarters.
        let unreachable = graph
            .issues
            .iter()
            .find(|issue| issue.kind == IssueKind::Unreachable)
            .expect("5 is unreachable");
        assert_eq!(unreachable.buildings, vec![5]);
        assert!(
            unreachable.message.contains("Building 5"),
            "{}",
            unreachable.message
        );
        assert!(graph
            .issues
            .iter()
            .any(|issue| issue.kind == IssueKind::Loop));
        assert!(!graph.is_loop_free());
    }

    #[test]
    fn the_checklist_reachability_rule_reads_the_graph() {
        let doc = empty_doc();
        let broken = faction(Some((1, 0, 0)), vec![building(1, 0), building(2, 99)]);
        let rules = RuleSet::default_rules();
        let checklist = rules.evaluate(&broken, &doc);
        let item = checklist
            .items
            .iter()
            .find(|item| item.id == "faction.reachable")
            .expect("the reachability item");
        assert!(!item.passed);
        assert!(item.message.contains("99"), "{}", item.message);
        assert_eq!(item.severity, crate::faction::Severity::Warning);

        let clean = TechGraph::from_faction(
            &faction(Some((1, 0, 0)), vec![building(1, 0), building(2, 1)]),
            &doc,
        );
        assert!(clean.is_loop_free());
        assert!(clean.summary().contains("Every building"));
    }

    /// A building row (23-byte record): BuildingID @0, RaceID @2, DependentBuildingID @16.
    fn tree_building(id: u16, requires: u16) -> Vec<u8> {
        let mut r = vec![0u8; 23];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2] = 1;
        r[16..18].copy_from_slice(&requires.to_le_bytes());
        r
    }

    fn tree_of(rows: &[(u16, u16)]) -> buildtree::RaceTree {
        let payload: Vec<u8> = rows
            .iter()
            .flat_map(|&(id, requires)| tree_building(id, requires))
            .collect();
        let db = Database::parse(&cff(&[(2029, 4, payload)])).unwrap();
        let doc = TableDoc::new(db);
        let trees = buildtree::load(&doc);
        trees.races.into_iter().next().unwrap()
    }

    #[test]
    fn the_auto_layout_layers_the_tree_by_depth() {
        // 1 root, 2 and 3 children of 1, 4 grandchild of 2.
        let tree = tree_of(&[(1, 0), (2, 1), (3, 1), (4, 2)]);
        let positions = positions(&tree, &layout::TreeLayouts::default());
        assert_eq!(
            positions.get(&1).unwrap()[1],
            0.0,
            "the root is the top row"
        );
        assert_eq!(
            positions.get(&2).unwrap()[1],
            positions.get(&3).unwrap()[1],
            "one layer"
        );
        assert!(
            positions.get(&2).unwrap()[0] != positions.get(&3).unwrap()[0],
            "side by side"
        );
        assert!(
            positions.get(&4).unwrap()[1] > positions.get(&2).unwrap()[1],
            "the grandchild sits a layer deeper"
        );
    }

    #[test]
    fn a_dragged_position_wins_over_the_auto_layout() {
        let tree = tree_of(&[(1, 0), (2, 1)]);
        let mut layouts = layout::TreeLayouts::default();
        let before = positions(&tree, &layouts);
        layouts.set_position(1, 2, [500.0, -50.0]);
        let after = positions(&tree, &layouts);
        assert_eq!(after.get(&2), Some(&[500.0, -50.0]));
        assert_eq!(
            before.get(&1),
            after.get(&1),
            "the others keep their auto position"
        );
    }

    #[test]
    fn every_node_has_a_position_even_unplaced() {
        let tree = tree_of(&[(1, 0), (2, 0), (3, 7), (4, 1)]);
        let positions = positions(&tree, &layout::TreeLayouts::default());
        assert_eq!(positions.len(), tree.nodes.len());
        assert!(bounds(&positions).is_some());
    }

    #[test]
    fn the_scripted_step_picks_a_mode_and_a_node() {
        let mut state = TechState::default();
        state.apply_step("list").unwrap();
        assert_eq!(state.mode, TechMode::List);
        state.apply_step("12").unwrap();
        assert_eq!(state.selected, Some(12));
        assert_eq!(state.mode, TechMode::Graph);
        state.apply_step("graph").unwrap();
        state.apply_step("fit").unwrap();
        assert!(state.graph.fit_all);
        assert!(state.apply_step("war").is_err());
    }

    /// The shipped database: every player race's tree is loop-free and fully reachable, so the
    /// checklist rule the graph feeds stays green on the game's own data.
    #[test]
    fn corpus_the_six_shipped_races_are_loop_free() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(doc) = TableDoc::load_install(Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        for race in 1..=6u8 {
            let faction = Faction::load(&doc, race).unwrap();
            let graph = TechGraph::from_faction(&faction, &doc);
            assert!(
                graph.is_loop_free(),
                "race {race} ({}): {:?}",
                graph.name,
                graph
                    .issues
                    .iter()
                    .map(|issue| issue.message.as_str())
                    .collect::<Vec<_>>()
            );
            assert!(!graph.tree.nodes.is_empty());
            assert!(graph.headquarters.len() == 3, "race {race} needs three HQs");
        }
    }
}
