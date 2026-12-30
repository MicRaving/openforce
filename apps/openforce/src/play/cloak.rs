// SPDX-License-Identifier: GPL-3.0-or-later
//! What the fog of war cloaks in the drawn world, and when (FOG-01, owner finding I1).
//!
//! The original lights its view with the fog's lit level per cell (`sf_game::fog`'s
//! `light_plane`: seen `0xFF`, a three-cell rim `0xC0`/`0x80`/`0x40`, explored `0x3F`,
//! unexplored 0) and its object renderer (`0x00891E10`) draws an entity only where that level
//! allows it:
//!
//! * figures (kind 1) and buildings (kind 2) from `0x40` up (`0x0089913F`): the seen area and
//!   its rim, not the explored-but-unseen ground;
//! * map objects (kind 3: trees, stones, resources, chests, monuments, portals) wherever the
//!   level is above 0, i.e. on explored ground;
//! * effects a figure's event starts only while that figure's cell shows units
//!   (`0x007A7020`), and shadows only from casters that are drawn (`0x0088AFC0`).
//!
//! The same object renderer and the terrain's fog texture are switched off whenever the camera
//! is the third-person, the scripted (cutscene) or the dialog one: `0x007A5B80` hands
//! `0x0089A40B` "camera mode is 2, 3 or 5" each frame and `0x008990FE(1)` then reports the fog
//! as inactive, so nothing is culled or darkened. The minimap's dots keep the fog in every mode.
//!
//! The port reads the level from the world's fog of the hero's seat, hides the scene nodes the
//! rule cloaks (a node's label names its kind and anchor cell), and makes the veil's state
//! (`sf_render::fogveil::VeilState`: the level and whether the camera shows it) that travels
//! with the frame.

use std::collections::BTreeSet;
use std::sync::Arc;

use sf_game::fog::LIGHT_SHOWS_UNITS;
use sf_game::{Cell, World};
use sf_render::math::Mat4;

use super::Game;

/// A scene node the fog may cloak.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cloaked {
    /// A building's body, decal or frame, by its anchor cell.
    Building(Cell),
    /// A map object (or a monument's banner), by its cell.
    Object(Cell),
}

/// The kind and cell a scene node's label names (`building K at X,Y`, `building decal ...`,
/// `building frame ...`, `object K at X,Y`, `monument K banner N at X,Y`); `None` for nodes the
/// fog does not cloak by label (the terrain, figures, which go by their slot).
pub(super) fn cloaked_of_label(label: &str) -> Option<Cloaked> {
    let cell_after_at = |rest: &str| -> Option<Cell> {
        let (_, at) = rest.rsplit_once(" at ")?;
        let (x, y) = at.split_once(',')?;
        Some(Cell::new(x.trim().parse().ok()?, y.trim().parse().ok()?))
    };
    if let Some(rest) = label.strip_prefix("building ") {
        return cell_after_at(rest).map(Cloaked::Building);
    }
    if label.starts_with("object ") || label.starts_with("monument ") {
        return cell_after_at(label).map(Cloaked::Object);
    }
    None
}

/// The fog's view of the world for the drawing: the lit level of the hero's seat and the scene
/// nodes it cloaks.
#[derive(Default)]
pub(super) struct Cloak {
    /// The lit level per cell (row-major), `None` while the fog is off.
    light: Option<Arc<Vec<u8>>>,
    side: u16,
    /// The world's fog revision and the seat the level was made for.
    made_from: Option<(u64, u16)>,
    /// The cloakable scene nodes and the node count they were read from.
    nodes: Vec<(usize, Cloaked)>,
    nodes_for: usize,
    /// Whether this frame's camera draws the fog (the strategic camera; not the third-person,
    /// cutscene or dialog one).
    drawn: bool,
    /// The cells of the seat's own buildings (drawn whatever the level).
    own_buildings: BTreeSet<Cell>,
    /// What the veil draws with the frame now being made: this map's ground, the level, the
    /// camera's say. It is handed over with the frame (`LiveApp::fog_veil`).
    veil: sf_render::fogveil::VeilState,
    /// Milliseconds the last lit level took to make (the probe reports it).
    light_ms: f32,
}

impl Cloak {
    /// The lit level of a cell: 255 while the fog is off.
    pub(super) fn level(&self, cell: Cell) -> u8 {
        let Some(light) = self.light.as_ref() else {
            return u8::MAX;
        };
        if cell.x >= self.side || cell.y >= self.side {
            return 0;
        }
        let i = usize::from(cell.y) * usize::from(self.side) + usize::from(cell.x);
        light.get(i).copied().unwrap_or(0)
    }

    /// Figures and buildings show here (`0x0089913F`).
    pub(super) fn shows_units(&self, cell: Cell) -> bool {
        !self.drawn || self.level(cell) >= LIGHT_SHOWS_UNITS
    }

    /// Map objects show here (`0x00891E10`, kind 3: explored).
    pub(super) fn shows_objects(&self, cell: Cell) -> bool {
        !self.drawn || self.level(cell) > 0
    }

    /// Whether a cloakable node shows.
    fn shows(&self, what: Cloaked) -> bool {
        match what {
            Cloaked::Building(cell) => self.own_buildings.contains(&cell) || self.shows_units(cell),
            Cloaked::Object(cell) => self.shows_objects(cell),
        }
    }

    /// Whether the fog is drawn this frame.
    pub(super) fn is_drawn(&self) -> bool {
        self.drawn
    }
}

impl Game {
    /// The seat whose fog the player sees: the hero's owner.
    pub(super) fn fog_seat(&self) -> u16 {
        self.figure(self.hero).map_or(0, |f| f.owner)
    }

    /// Bring the cloak up to date for this frame. `directed` is true while a cutscene's, a
    /// dialog's or the travel cloak's camera owns the shot (the engine's scripted and dialog
    /// modes); the third-person camera is read here.
    pub(super) fn update_cloak(&mut self, directed: bool) {
        let seat = self.fog_seat();
        let enabled =
            self.world.visibility.is_enabled() && self.world.visibility.seat(seat).is_some();
        if !enabled {
            self.fog_cloak.light = None;
            self.fog_cloak.veil.light = None;
            self.fog_cloak.made_from = None;
            self.fog_cloak.drawn = false;
            return;
        }
        let rev = self.world.visibility.revision();
        if self.fog_cloak.made_from != Some((rev, seat)) {
            if let Some(fog) = self.world.visibility.seat(seat) {
                let started = std::time::Instant::now();
                let light = Arc::new(fog.light_plane());
                self.fog_cloak.light_ms = started.elapsed().as_secs_f32() * 1000.0;
                self.fog_cloak.side = fog.side();
                self.publish_veil_map();
                self.fog_cloak.veil.light = Some(light.clone());
                self.fog_cloak.light = Some(light);
            }
            self.fog_cloak.made_from = Some((rev, seat));
        }
        self.fog_cloak.drawn = !self.camera.third_person && !directed;
        self.fog_cloak.veil.shown = self.fog_cloak.drawn;
        self.fog_cloak.own_buildings = self
            .world
            .buildings
            .iter()
            .filter(|(_, b)| b.owner == seat)
            .map(|(_, b)| b.cell)
            .collect();
    }

    /// Hand the veil the ground once per map (`OPENFORCE_FOG_LOOK=original` picks the
    /// original's look, `off` no veil).
    fn publish_veil_map(&mut self) {
        if self.fog_cloak.veil.map.is_some() {
            return;
        }
        let side = self.world.grid.size();
        if side < 2 {
            return;
        }
        let mut heights = Vec::with_capacity(usize::from(side) * usize::from(side));
        for y in 0..side {
            for x in 0..side {
                heights.push(f32::from(self.world.grid.height(Cell::new(x, y))) * 0.01);
            }
        }
        // The water's own surface over the ground (FOG-01-WATER): the veil's height-aware edge
        // must measure a lake or a sea pixel against the body's level, not the bed under it, or
        // a lake under a dark veil keeps part of its picture. The engine binds the same fog
        // texture on the water draws as on the terrain and reads only the cell's level
        // (0x007B8C60, 0x007B8E20, 0x00898EC8).
        let mut surface = heights.clone();
        for (x, y, level) in sf_render::fluid::water_cells(&self.live.scene) {
            if let Some(slot) = surface.get_mut(y * usize::from(side) + x) {
                *slot = level.max(*slot);
            }
        }
        let sea = sf_render::fluid::sea_level();
        for (i, h) in heights.iter().enumerate() {
            if let Some(slot) = surface.get_mut(i) {
                // The open sea: a cell whose ground stands under the sea plane carries the sea's
                // surface (the veil's own ocean-body test, `ocean_share`), and the void past the
                // map's cells with it.
                if *h < sea - 0.5 {
                    *slot = slot.max(sea);
                }
            }
        }
        let map = sf_render::fogveil::VeilMap::with_surface(
            side,
            heights,
            surface,
            sf_render::std_camera::CELL_SIZE,
        );
        let look = match std::env::var("OPENFORCE_FOG_LOOK").as_deref() {
            Ok("original") => sf_render::fogveil::Look::Original,
            Ok("off") => sf_render::fogveil::Look::Off,
            _ => sf_render::fogveil::Look::Modern,
        };
        self.fog_cloak.veil.look = look;
        self.fog_cloak.veil.map = map.map(Arc::new);
    }

    /// Hide what the fog cloaks this frame: figures by their slot, buildings and map objects by
    /// their nodes. Nothing is hidden while the camera does not draw the fog.
    pub(super) fn apply_cloak(&mut self, transforms: &mut [Mat4]) {
        if !self.world.visibility.is_enabled() {
            return;
        }
        for fig in &self.live.figures {
            if !self.seen_by_player(fig.index) {
                if let Some(slot) = transforms.get_mut(fig.node) {
                    *slot = sf_render::hidden_transform();
                }
            }
        }
        if !self.fog_cloak.drawn || self.fog_cloak.light.is_none() {
            return;
        }
        let count = self.live.scene.nodes.len();
        if self.fog_cloak.nodes_for != count {
            self.fog_cloak.nodes = self
                .live
                .scene
                .nodes
                .iter()
                .enumerate()
                .filter_map(|(i, n)| cloaked_of_label(&n.label).map(|c| (i, c)))
                .collect();
            self.fog_cloak.nodes_for = count;
        }
        // A site's parts and a fallen building's debris (DESTRUCT-01) stand in for the body: they
        // show where it would.
        for (id, node, at) in self.live.buildup.nodes().chain(self.live.collapse.nodes()) {
            let cell = self.world.rts.records.get(&id).map_or_else(
                || {
                    let along = |v: f32| (v / sf_render::std_camera::CELL_SIZE).max(0.0) as u16;
                    Cell::new(along(at.x), along(at.z))
                },
                |r| r.cell,
            );
            if !self.fog_cloak.shows(Cloaked::Building(cell)) {
                if let Some(slot) = transforms.get_mut(node) {
                    *slot = sf_render::hidden_transform();
                }
            }
        }
        for &(node, what) in &self.fog_cloak.nodes {
            if !self.fog_cloak.shows(what) {
                if let Some(slot) = transforms.get_mut(node) {
                    *slot = sf_render::hidden_transform();
                }
            }
        }
    }

    /// Whether the fog lets the player see a building at `cell` (picking, hovering).
    pub(super) fn cloak_shows_building(&self, cell: Cell) -> bool {
        self.fog_cloak.shows(Cloaked::Building(cell))
    }

    /// Whether the fog lets the player see a map object at `cell` (picking, chests, effects).
    pub(super) fn cloak_shows_object(&self, cell: Cell) -> bool {
        self.fog_cloak.shows_objects(cell)
    }

    /// The fog's state for the probes: whether it is on, drawn by this camera, and how many
    /// scene nodes it cloaks now.
    pub fn fog_probe(&self) -> serde_json::Value {
        let hidden = if self.fog_cloak.drawn && self.fog_cloak.light.is_some() {
            self.fog_cloak
                .nodes
                .iter()
                .filter(|(_, w)| !self.fog_cloak.shows(*w))
                .count()
        } else {
            0
        };
        // Buildings (not the seat's own) the fog cloaks now.
        let hidden_buildings = self
            .world
            .buildings
            .iter()
            .filter(|(_, b)| !self.cloak_shows_building(b.cell))
            .count();
        let veil = sf_render::fogveil::stats();
        serde_json::json!({
            "enabled": self.world.visibility.is_enabled(),
            "drawn": self.fog_cloak.is_drawn(),
            // The sim fog's revision: it changes whenever a pass or a reveal alters a grid
            // (FOG-01), so a scenario can prove a script's RevealUnExplored reached the sim.
            "revision": self.world.visibility.revision(),
            "hidden_nodes": hidden,
            "hidden_buildings": hidden_buildings,
            // Cells that show units now (lit 0x40 and up): seen, rim and lingering ground.
            "lit_cells": self
                .fog_cloak
                .light
                .as_ref()
                .map_or(0, |l| l.iter().filter(|v| **v >= LIGHT_SHOWS_UNITS).count()),
            "hidden_figures": self
                .live
                .figures
                .iter()
                .filter(|f| !self.seen_by_player(f.index))
                .count(),
            "veil_drawn": veil.drawn,
            "veil_prepare_us": veil.prepare_us,
            "light_ms": self.fog_cloak.light_ms,
        })
    }
}

impl sf_render::VeilSource for Game {
    /// The veil of the frame just made.
    fn fog_veil(&mut self) -> sf_render::fogveil::VeilState {
        self.fog_cloak.veil.clone()
    }
}

/// The world's own test of the rule, for the sim side (kept here so the app and the probes
/// agree): may `seat` see the figure in `slot` while the fog is drawn?
pub(super) fn figure_shows(world: &World, cloak: &Cloak, seat: u16, slot: u16) -> bool {
    let Some(f) = world.figure(slot) else {
        return false;
    };
    if f.is_free() {
        return false;
    }
    if f.owner == seat {
        return true;
    }
    if world.hidden_from_enemies(slot) {
        return false;
    }
    cloak.shows_units(f.cell)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_labels_name_their_kind_and_cell() {
        assert_eq!(
            cloaked_of_label("building 12 at 40,51"),
            Some(Cloaked::Building(Cell::new(40, 51)))
        );
        assert_eq!(
            cloaked_of_label("building decal 12 at 40,51"),
            Some(Cloaked::Building(Cell::new(40, 51)))
        );
        assert_eq!(
            cloaked_of_label("object 1203 at 7,9"),
            Some(Cloaked::Object(Cell::new(7, 9)))
        );
        assert_eq!(
            cloaked_of_label("monument 3 banner 1 at 300,12"),
            Some(Cloaked::Object(Cell::new(300, 12)))
        );
        assert_eq!(cloaked_of_label("figure 17"), None);
        assert_eq!(cloaked_of_label("terrain"), None);
        assert_eq!(cloaked_of_label("object 12"), None);
    }

    #[test]
    fn the_levels_cloak_units_before_objects() {
        // Seen, the rim's last step, explored, unexplored on the first row.
        let mut light = vec![0u8; 16];
        light.splice(0..3, [0xFF, 0x40, 0x3F]);
        let cloak = Cloak {
            light: Some(Arc::new(light)),
            side: 4,
            drawn: true,
            ..Cloak::default()
        };
        let c = |x| Cell::new(x, 0);
        assert!(cloak.shows_units(c(0)) && cloak.shows_units(c(1)));
        assert!(!cloak.shows_units(c(2)) && cloak.shows_objects(c(2)));
        assert!(!cloak.shows_objects(c(3)));
        assert!(!cloak.shows(Cloaked::Building(c(2))));
        // Off in the third-person, cutscene and dialog cameras.
        let off = Cloak {
            drawn: false,
            ..cloak
        };
        assert!(off.shows_units(c(3)) && off.shows_objects(c(3)));
    }
}
