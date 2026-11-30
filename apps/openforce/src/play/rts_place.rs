// SPDX-License-Identifier: GPL-3.0-or-later
//! Placing a building by hand and pointing at buildings (RTS-01-15, RTS-01-18): the preview of
//! a chosen plan (the building's mesh under the pointer, its footprint marked green where it
//! fits and red where it does not), the pick of a building by its drawn shape, and the marker of
//! the selected building.

use std::collections::BTreeMap;

use sf_game::figure::figure_flags;
use sf_game::map::cell_flags as cf;
use sf_game::Cell;
use sf_render::marks::{Circle, Marks, Occluder, Side};
use sf_render::math::Mat4;
use sf_render::std_camera::{CELL_SIZE, HEIGHT_UNIT};

use super::Game;

/// What the preview keeps between frames.
#[derive(Clone, Debug, Default)]
pub struct Preview {
    /// The scene node of each building type's preview mesh (added once, hidden when unused).
    pub nodes: BTreeMap<u8, usize>,
    /// Each building type's height in world units (its mesh's top), for the pick.
    pub heights: BTreeMap<u8, f32>,
    /// The cell the preview stands on this frame and whether the building fits there.
    pub at: Option<(Cell, bool)>,
    /// The footprint cells of this frame's preview, `(dx, dy, free)`: the heat map's one colour
    /// per cell (green for a cell the building may cover, red for one it may not).
    pub cells: Vec<(i32, i32, bool)>,
    /// The window size of the last frame (the click handlers have no viewport).
    pub viewport: (u32, u32),
}

/// The building angle a fresh plan starts at: the original's command row places at angle 0
/// (RTS-01-15; the command `0xFB3` carries the angle the client sends). The player's turn while
/// placing is `Game::placing_angle` (r63, item 15).
pub const PLACE_ANGLE: u16 = 0;

/// Hide every node a preview's draw added from `before` on and report whether the first one
/// (the body, the node the pointer moves) exists (O5-22). A building kind with a moving part is
/// drawn as body + decal + scaffold (three nodes, RENDER-01-31): the preview once required exactly
/// one new node, so for those kinds it returned with all three left standing at the anchor (the
/// avatar's cell) - an empty ghost building next to the hero, a new one at every arming. The
/// decal and scaffold never show in a preview, so they stay hidden for good.
pub(super) fn settle_preview_nodes(
    nodes: &mut [sf_render::Node],
    base_transforms: &mut [Mat4],
    before: usize,
) -> bool {
    if nodes.len() <= before {
        return false;
    }
    let hidden = sf_render::hidden_transform();
    for (i, node) in nodes.iter_mut().enumerate().skip(before) {
        node.transform = hidden;
        if let Some(slot) = base_transforms.get_mut(i) {
            *slot = hidden;
        }
    }
    true
}

impl Game {
    /// Put the preview mesh of a building type into the scene (once per type), hidden.
    ///
    /// The kind's drawable is looked up in the game's one object library and its textures are
    /// shared with the construction cache (placestutter20): before this, every first plan click
    /// of a kind read `sql_object.lua` + `sql_building.lua` again and the placement decoded the
    /// preview's textures a second time.
    pub(super) fn ensure_preview(&mut self, kind: u8) {
        if self.rts.preview.nodes.contains_key(&kind) {
            return;
        }
        let anchor = self
            .world
            .figure(self.hero)
            .map_or(Cell::new(1, 1), |f| f.cell);
        // The mesh the background warm-up prepared: only its node is left to make.
        if let Some(mesh) = self.rts.construction.previews.get(&kind).copied() {
            let hidden = sf_render::hidden_transform();
            self.live.scene.nodes.push(sf_render::Node {
                mesh,
                transform: hidden,
                kind: sf_render::NodeKind::Object,
                label: format!("building {kind} at {},{}", anchor.x, anchor.y),
                skinned: false,
            });
            self.live.base_transforms.push(hidden);
            let node = self.live.scene.nodes.len() - 1;
            self.rts.preview.nodes.insert(kind, node);
            self.scene_changed = Some(self.sim_tick());
            return;
        }
        // Not prepared yet (clicked before its turn): built now, once.
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let mut cache = sf_render::objects::DrawableCache::without_decals();
        let before = self.live.scene.nodes.len();
        let c = &mut self.rts.construction;
        let library = c
            .library
            .get_or_insert_with(|| sf_render::objects::ObjectLibrary::load(art));
        // The preview moves under the pointer: no decal draped at the anchor.
        let report = sf_render::objects::add_preview_objects(
            &self.world,
            art,
            library,
            &[sf_render::objects::Placement {
                kind: sf_render::objects::PlacedKind::Building(kind),
                cell: anchor,
                angle: PLACE_ANGLE,
                adorn: None,
            }],
            &mut self.live.scene,
            &mut self.live.base_transforms,
            &mut cache,
            &mut c.cache,
        );
        if report.buildings_drawn == 0 {
            return;
        }
        if !settle_preview_nodes(
            &mut self.live.scene.nodes,
            &mut self.live.base_transforms,
            before,
        ) {
            return;
        }
        self.rts.preview.nodes.insert(kind, before);
        self.scene_changed = Some(self.sim_tick());
    }

    /// The height of a building type's mesh (its top above the ground, world units).
    pub(super) fn building_height(&self, kind: u8) -> f32 {
        if let Some(h) = self.rts.preview.heights.get(&kind) {
            return *h;
        }
        // In a drawn frame every kind is read in one pass over the scene's nodes (perf16): the
        // height is the top vertex of the first node labelled `building {kind} at ...`, and the
        // nodes do not change between the frame's reads of it.
        if let Some(heights) = self.cached_building_heights() {
            return heights.height(kind).unwrap_or(2.0 * CELL_SIZE);
        }
        let prefix = format!("building {kind} at ");
        self.live
            .scene
            .nodes
            .iter()
            .find(|n| n.label.starts_with(&prefix))
            .and_then(|n| self.live.scene.meshes.get(n.mesh))
            .map(|m| {
                m.vertices
                    .iter()
                    .map(|v| v.position[1])
                    .fold(0.0f32, f32::max)
            })
            .unwrap_or(2.0 * CELL_SIZE)
    }

    /// Each frame: remember the window, put the preview under the pointer while a plan is
    /// chosen, and hide every other preview node.
    pub(super) fn place_preview(&mut self, transforms: &mut [Mat4], viewport: (u32, u32)) {
        self.rts.preview.viewport = viewport;
        self.place_plan_ghosts(transforms);
        self.rts.preview.at = None;
        self.rts.preview.cells.clear();
        let over_ui = self
            .ui
            .as_ref()
            .is_some_and(crate::ingame::GameUi::pointer_over_ui);
        let cell = self
            .rts
            .placing
            .filter(|_| !over_ui)
            .and(self.cursor)
            .and_then(|at| self.cell_under(at, viewport));
        for (kind, node) in &self.rts.preview.nodes {
            let Some(slot) = transforms.get_mut(*node) else {
                continue;
            };
            match cell.filter(|_| self.rts.placing == Some(*kind)) {
                Some(c) => {
                    *slot = sf_render::objects::building_transform(
                        &self.world,
                        *kind,
                        c,
                        self.placing_angle(),
                    );
                }
                None => *slot = sf_render::hidden_transform(),
            }
        }
        if let (Some(kind), Some(c)) = (self.rts.placing, cell) {
            let player = self.figure(self.hero).map_or(1, |f| f.owner);
            let affordable = self.world.can_afford_building(player, kind).is_ok();
            // RTS-01-10's anchor test: no gatherable object on the eight cells around the anchor.
            let near_resource = (0..8).any(|d| {
                c.step(sf_game::Direction::new(d)).is_some_and(|n| {
                    self.world
                        .rts
                        .objects
                        .resources
                        .values()
                        .any(|o| o.cell == n)
                })
            });
            let global_ok = affordable && !near_resource;
            let angle = self.placing_angle();
            self.rts.preview.cells = self
                .world
                .building_cells(kind, angle)
                .into_iter()
                .map(|(dx, dy, _)| (dx, dy, global_ok && self.footprint_cell_free(c, dx, dy)))
                .collect();
            let fits = self.world.site_free(kind, c, angle) && affordable;
            self.rts.preview.at = Some((c, fits));
        }
    }

    /// One cell of a building's footprint, by RTS-01-10's cell tests (the footprint check
    /// 0x006D7D30): inside the map's rim (`1..size-2`), not a blocked, building-field, object,
    /// water, work or shore cell, in a sector and without a figure on it.
    ///
    /// `World::site_free` is the whole-footprint verdict; this is the same rule for one cell, so
    /// the placement heat map can show which cells of the footprint are blocked.
    fn footprint_cell_free(&self, cell: Cell, dx: i32, dy: i32) -> bool {
        let size = i32::from(self.world.grid.size());
        let (x, y) = (i32::from(cell.x) + dx, i32::from(cell.y) + dy);
        if x <= 0 || y <= 0 || x >= size - 1 || y >= size - 1 {
            return false;
        }
        let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
            return false;
        };
        let here = Cell::new(x, y);
        let Some(state) = self.world.grid.cell(here) else {
            return false;
        };
        if state.flags
            & (cf::BUILDING_FIELD | cf::BLOCKED | cf::OBJECT | cf::WATER | cf::WORK | cf::SHORE)
            != 0
        {
            return false;
        }
        if state.sector == 0 {
            return false;
        }
        !self
            .world
            .figures()
            .any(|(_, f)| !f.is_free() && !f.has_flag(figure_flags::DEAD) && f.cell == here)
    }

    /// The building the ray through a window pixel meets first (its footprint cells as boxes as
    /// tall as its mesh, `building_hits`), whatever else stands in the way: the orders' pick.
    /// A left click and the hover ring use the same nearest hit over every body (`select_pick`).
    pub fn building_under(&self, at: (f32, f32), viewport: (u32, u32)) -> Option<u16> {
        match super::pickrule::nearest(&self.building_hits(at, viewport))?.what {
            super::pickrule::Picked::Building(b) => Some(b),
            _ => None,
        }
    }

    /// The RTS marks of this frame: the preview's footprint cell by cell (green where that cell
    /// of the building may stand, red where it may not) and the ring of the selected building.
    pub(super) fn rts_marks(&self, marks: &mut Marks) {
        if let (Some(kind), Some((cell, fits))) = (self.rts.placing, self.rts.preview.at) {
            let cells: Vec<(i32, i32, bool)> = if self.rts.preview.cells.is_empty() {
                self.world
                    .building_cells(kind, self.placing_angle())
                    .into_iter()
                    .map(|(dx, dy, _)| (dx, dy, fits))
                    .collect()
            } else {
                self.rts.preview.cells.clone()
            };
            for (dx, dy, free) in cells {
                marks.cells.push(sf_render::marks::CellMark {
                    at: [
                        (f32::from(cell.x) + dx as f32) * CELL_SIZE,
                        (f32::from(cell.y) + dy as f32) * CELL_SIZE,
                    ],
                    half: CELL_SIZE * 0.5,
                    side: if free { Side::Own } else { Side::Hostile },
                });
            }
        }
        // DropPoint (idea from the DropPoint mod, author not named in its README): where the workers of
        // the building being placed, or of the selected one, deliver their goods. Display only.
        for (at, side) in self.drop_point_cells() {
            // The filled cell plus a small ring round it: the heat map's quad alone is faint on grass.
            marks.cells.push(drop_mark(at, side));
            marks.circles.push(Circle {
                at: [f32::from(at.x) * CELL_SIZE, f32::from(at.y) * CELL_SIZE],
                radius: CELL_SIZE * 0.8,
                side,
                hover: false,
            });
        }
        if let Some(r) = self
            .rts
            .building
            .and_then(|b| self.world.rts.records.get(&b))
        {
            let cells = self.world.building_cells(r.kind, r.angle);
            let n = cells.len().max(1) as f32;
            let (sx, sy) = cells.iter().fold((0.0, 0.0), |(x, y), (dx, dy, _)| {
                (x + *dx as f32, y + *dy as f32)
            });
            let (cx, cy) = (sx / n, sy / n);
            let reach = cells
                .iter()
                .map(|(dx, dy, _)| (*dx as f32 - cx).hypot(*dy as f32 - cy))
                .fold(0.0f32, f32::max);
            let ground = f32::from(self.world.grid.height(r.cell)) * HEIGHT_UNIT;
            let fraction = sf_render::objects::construction_fraction(r.build_up, r.build_max);
            let height = self.building_height(r.kind) * fraction.max(0.1);
            // The one ring of the selected building (the owner's round-62 `two_circles` and
            // `detached_circle`): it stands at the drawn body's base centre - the same spot
            // the hover's ring and the health bar read - so it is centred on the building even
            // where the mesh's own ground plan parts from its footprint; the footprint centre
            // stays the fallback while the body has no node.
            let centre = self.building_ring_at(r.kind, r.cell, r.angle);
            marks.circles.push(Circle {
                at: centre,
                // The ring's radius is the building's select size, the same rule the hover's
                // ring follows (`SetSelectSize(selectionscaling)`, 0x00887F30; round-61 item
                // 49a: one circle for hover and click).
                radius: sf_render::objects::building_select_ring_radius(u16::from(
                    self.world.engine_building(r.kind),
                )),
                side: self.building_ring_side(r.owner, r.race),
                hover: false,
            });
            // The body hides the ring where it stands in front of it - its own silhouette, as the
            // hovered ring has; a footprint-wide column hid the whole back half (marks-r64). The
            // column stays the stand-in while the body has no node.
            marks.occluders.push(
                self.building_occluder(r.kind, r.cell, centre)
                    .unwrap_or_else(|| {
                        Occluder::column(
                            [centre[0], centre[1], ground],
                            height.max(0.1),
                            (reach + 0.5) * CELL_SIZE,
                        )
                    }),
            );
        }
    }
}

impl Game {
    /// The selected building's ring colour: by the record's owner, which the fall leaves in the
    /// word through the sink window (0x006D85E0 never writes it, RTS-01-105), so a building the
    /// player destroyed keeps the player's side while it sinks.
    fn building_ring_side(&self, owner: u16, race: u8) -> Side {
        self.side_of_building(owner, race)
    }

    /// The selected building's ring side by name (the scenario probe `rts.building_ring`).
    pub fn selected_building_ring(&self) -> Option<String> {
        let r = self.world.rts.records.get(&self.rts.building?)?;
        Some(format!("{:?}", self.building_ring_side(r.owner, r.race)))
    }
}

/// One DropPoint cell as a heat-map square.
fn drop_mark(at: Cell, side: Side) -> sf_render::marks::CellMark {
    sf_render::marks::CellMark {
        at: [f32::from(at.x) * CELL_SIZE, f32::from(at.y) * CELL_SIZE],
        half: CELL_SIZE * 0.5,
        side,
    }
}

impl Game {
    /// The DropPoint switch (`Game.DropPoint`, default on): display only, the sim never reads it.
    pub fn drop_point_on(&self) -> bool {
        self.settings.int("Game", "DropPoint", 1) != 0
    }

    /// Every cell DropPoint lights this frame (empty with the switch off): the building being
    /// placed and the selected building of the player's.
    pub fn drop_point_cells(&self) -> Vec<(Cell, Side)> {
        let mut out = Vec::new();
        if !self.drop_point_on() {
            return out;
        }
        if let (Some(kind), Some((cell, _))) = (self.rts.placing, self.rts.preview.at) {
            let race = self
                .world
                .rts
                .catalog
                .as_ref()
                .map_or(0, |c| c.buildings.get(&kind).map_or(0, |d| d.race));
            out.extend(self.drop_cells(kind, cell, self.placing_angle(), race, self.player()));
        }
        if let Some(r) = self
            .rts
            .building
            .and_then(|b| self.world.rts.records.get(&b))
            .filter(|r| r.owner == self.player())
        {
            out.extend(self.drop_cells(r.kind, r.cell, r.angle, r.race, r.owner));
        }
        out
    }
    /// The cell a building's workers stand on to deliver goods: the first walkable cell, searched
    /// outward from the anchor in square rings, that lies outside the building's own solid cells
    /// (the worker walks to its building's door, `World::door_of`: the nearest standing place to
    /// the anchor, 12 rings at most) and in the anchor's walk sector.
    pub fn drop_cell(&self, kind: u8, anchor: Cell, angle: u16) -> Option<Cell> {
        let own: std::collections::BTreeSet<(i32, i32)> = self
            .world
            .building_cells(kind, angle)
            .into_iter()
            .filter(|(_, _, bits)| bits & sf_game::footprint::mask_bits::SOLID != 0)
            .map(|(dx, dy, _)| (i32::from(anchor.x) + dx, i32::from(anchor.y) + dy))
            .collect();
        let size = i32::from(self.world.grid.size());
        let sector = self.world.grid.sector(anchor);
        for ring in 0..=12i32 {
            for dy in -ring..=ring {
                for dx in -ring..=ring {
                    if dx.abs().max(dy.abs()) != ring {
                        continue;
                    }
                    let (x, y) = (i32::from(anchor.x) + dx, i32::from(anchor.y) + dy);
                    if x <= 0 || y <= 0 || x >= size - 1 || y >= size - 1 || own.contains(&(x, y)) {
                        continue;
                    }
                    let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                        continue;
                    };
                    let cell = Cell::new(x, y);
                    let Some(state) = self.world.grid.cell(cell) else {
                        continue;
                    };
                    if state.flags & cf::WORK != 0
                        || !self.world.grid.passable(cell)
                        || (sector != 0 && state.sector != sector)
                    {
                        continue;
                    }
                    return Some(cell);
                }
            }
        }
        None
    }

    /// The cells DropPoint lights for a building of `kind` at `anchor` (RTS-01-46): its own door
    /// (yellow) for every building whose workers bring something home, and, for a gatherer's
    /// building of a race with a refinery, the door of the refinery the load goes to instead when
    /// one stands within reach (blue; `World::store_near`, 0x006D97D0).
    pub fn drop_cells(
        &self,
        kind: u8,
        anchor: Cell,
        angle: u16,
        race: u8,
        owner: u16,
    ) -> Vec<(Cell, Side)> {
        use sf_game::rts::construction::{workplace, Work};
        // A faction's building plays its engine building's role (FACTION-01).
        let Some(place) = workplace(self.world.engine_building(kind)) else {
            return Vec::new();
        };
        if matches!(
            place.work,
            Work::Produce(_) | Work::Breed | Work::Plant | Work::Other
        ) {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(c) = self.drop_cell(kind, anchor, angle) {
            out.push((c, Side::Neutral));
        }
        if let Work::Gather(resource) = place.work {
            let refinery = sf_game::rts::economy::refinery_for(
                resource,
                self.world.engine_race(race),
                self.world.engine_building(kind),
            )
            .and_then(|k| {
                self.world
                    .store_near(anchor, self.world.faction_building(race, k), owner)
            })
            .and_then(|id| self.world.rts.records.get(&id));
            if let Some(r) = refinery {
                if let Some(c) = self.drop_cell(r.kind, r.cell, r.angle) {
                    out.push((c, Side::Object));
                }
            }
        }
        out
    }

    /// The preview's cell and whether the building fits there (the scenario harness reads it).
    pub fn rts_preview(&self) -> Option<(Cell, bool)> {
        self.rts.preview.at
    }

    /// The preview's footprint cells and whether each may take the building (the heat map's
    /// green and red cells; the scenario harness reads them).
    pub fn preview_cells(&self) -> &[(i32, i32, bool)] {
        &self.rts.preview.cells
    }

    /// The building plans the command row offers: those of the first selected worker's race,
    /// else the human ones (the scenario harness reads them).
    pub fn rts_plan_kinds(&self) -> Vec<u8> {
        let player = self.figure(self.hero).map_or(1, |f| f.owner);
        let race = self
            .selection
            .iter()
            .filter(|s| self.world.is_worker(**s))
            .find_map(|s| self.figure(*s))
            .map_or(1, |f| f.race);
        self.world.building_plans(player, race)
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_render::{Node, NodeKind};

    fn node(label: &str) -> Node {
        Node {
            mesh: 0,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Object,
            label: label.to_string(),
            skinned: false,
        }
    }

    /// O5-22: an animated building's preview draw adds body, decal and scaffold nodes (since
    /// commit 0597fc594); all three must end up hidden and the kind must be remembered by its
    /// body node, not dropped (which left them standing at the avatar's cell).
    #[test]
    fn a_three_node_preview_is_hidden_whole_and_keeps_its_body() {
        let mut nodes = vec![
            node("figure"),
            node("building"),
            node("decal"),
            node("frame"),
        ];
        let mut transforms = vec![Mat4::IDENTITY; 4];
        assert!(settle_preview_nodes(&mut nodes, &mut transforms, 1));
        let hidden = sf_render::hidden_transform();
        assert_eq!(
            transforms[0],
            Mat4::IDENTITY,
            "an earlier node is untouched"
        );
        assert_eq!(nodes[0].transform, Mat4::IDENTITY);
        for i in 1..4 {
            assert_eq!(transforms[i], hidden, "node {i} frame transform");
            assert_eq!(nodes[i].transform, hidden, "node {i} scene transform");
        }
    }

    #[test]
    fn a_preview_that_added_nothing_is_refused() {
        let mut nodes = vec![node("figure")];
        let mut transforms = vec![Mat4::IDENTITY];
        assert!(!settle_preview_nodes(&mut nodes, &mut transforms, 1));
    }

    #[test]
    fn a_single_node_preview_still_works() {
        let mut nodes = vec![node("building")];
        let mut transforms = vec![Mat4::IDENTITY];
        assert!(settle_preview_nodes(&mut nodes, &mut transforms, 0));
        assert_eq!(transforms[0], sf_render::hidden_transform());
    }
}
