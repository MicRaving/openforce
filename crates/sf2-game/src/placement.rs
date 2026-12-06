// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a building may stand (`SF2-RTS-PLACE`): the footprint rows, the water test, the no-build
//! areas of chunk `1021` and the things already on the ground.
//!
//! The engine keeps a footprint as **rows** `{z, x, len}` of walk nodes (0.7 world units). The
//! placement driver (`src: 0x008268E0 [decomp]`) runs three tests over them:
//!
//! 1. the rows, grown twice, must lie on free cells of a grid (`src: 0x00842220`, `0x00A83740
//!    [decomp]`) - the grid's identity was not read, so the world stands in with *the footprints of
//!    the other buildings* (no growth: the margin's width was not read);
//! 2. no covered cell may have water flag bit 0 (`src: 0x00802870 [decomp]`, node -> cell by
//!    `ceil(node / 2)`);
//! 3. no entity whose bounds meet a row box may be in the way (`src: 0x00826630 [decomp]`):
//!    a resource node always, a no-build area (its sphere of radius `extent`, tested per axis,
//!    `src: 0x0051F420 [decomp]`) always, an object that carries a loot, lever, portal,
//!    travel-stone or type-2 aspect, a figure that carries loot, and a living figure of another
//!    owner. The figures of the ordering player stay out of the way (the engine refuses one whose
//!    job cannot be interrupted; that test is not modelled).
//!
//! **Stand-in:** the rows themselves. The engine rasterises the building model's collision mesh
//! (`src: 0x00823EE0`, `0x0051D290 [decomp]`), which no lane reads yet; the rectangle of the 9008
//! row's two footprint floats, centred on the point, is rasterised instead. An entity is tested by
//! its position, not its bounds, and a building of the NPC table (9007) has no footprint here.

use sf2_map::entity::{ASPECT_LEVER, ASPECT_PORTAL, ASPECT_TRAVEL_STONE};
use sf2_map::{AreaError, Areas, Map, Objects, FLAG_WATER};

use crate::chain::Phase;
use crate::economy::Refusal;
use crate::world::{Entity, EntityClass, EntityId, World};

/// Chunk `1001`'s id (map objects).
const ID_OBJECTS: u16 = 1001;
/// Chunk `1021`'s id (no-build areas).
pub(crate) const ID_NO_BUILD: u16 = 1021;

/// A walk node's edge in world units (`src: 0x00826630 [decomp]`: rows are scaled by 0.7).
pub const NODE: f32 = 0.7;

/// The aspect type the engine's object test names beside loot, lever, portal and travel stone
/// (`src: 0x008268E0 [decomp]`); what it is was not read.
const ASPECT_UNNAMED_BLOCKER: u16 = 2;

/// One no-build area (chunk `1021`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoBuild {
    /// The centre, `[x, z]`.
    pub at: [f32; 2],
    /// The radius.
    pub extent: f32,
}

/// What the map itself puts in the way of building: map data, rebuilt by every load.
#[derive(Debug, Clone, Default)]
pub struct MapObstacles {
    areas: Vec<NoBuild>,
    /// The objects with a lever, portal, travel-stone or type-2 aspect (loot is asked of the
    /// world's live loot state).
    objects: Vec<EntityId>,
}

impl MapObstacles {
    /// Read chunk `1021` and the blocking aspects of chunk `1001`. `entities` is the world's list in
    /// load order, so the i-th object of the map is the i-th [`EntityClass::Object`] entry.
    ///
    /// # Errors
    ///
    /// [`AreaError`] when chunk `1021` does not parse.
    pub(crate) fn read(map: &Map, entities: &[Entity]) -> Result<Self, AreaError> {
        let areas = match map.chunk(ID_NO_BUILD) {
            Some(chunk) => Areas::parse(chunk.raw())?
                .areas()
                .iter()
                .map(|area| {
                    let at = area.positioned().position();
                    NoBuild {
                        at: [at[0], at[2]],
                        extent: area.extent(),
                    }
                })
                .collect(),
            None => Vec::new(),
        };
        let mut objects = Vec::new();
        if let Some(Ok(table)) = map
            .chunk(ID_OBJECTS)
            .map(|chunk| Objects::parse(chunk.raw()))
        {
            let ids = entities
                .iter()
                .filter(|entity| entity.class == EntityClass::Object)
                .map(|entity| entity.id);
            for (object, id) in table.objects().iter().zip(ids) {
                let blocks = object.entity().aspects().iter().any(|aspect| {
                    [
                        ASPECT_UNNAMED_BLOCKER,
                        ASPECT_LEVER,
                        ASPECT_PORTAL,
                        ASPECT_TRAVEL_STONE,
                    ]
                    .contains(&aspect.kind())
                });
                if blocks {
                    objects.push(id);
                }
            }
        }
        Ok(Self { areas, objects })
    }
}

/// One footprint row, in walk nodes: the nodes `x .. x + len` of the node line `z`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    /// The node line.
    pub z: i32,
    /// The first node.
    pub x: i32,
    /// How many nodes.
    pub len: i32,
}

impl Row {
    /// The world box the row covers, `([x0, z0], [x1, z1])` (`src: 0x00826630 [decomp]`).
    #[must_use]
    pub fn bounds(&self) -> ([f32; 2], [f32; 2]) {
        (
            [self.x as f32 * NODE, self.z as f32 * NODE],
            [
                (self.x + self.len) as f32 * NODE,
                (self.z + 1) as f32 * NODE,
            ],
        )
    }

    /// The terrain cells the water test reads for the row: `(z, x range)`, each node number halved
    /// and rounded up (`src: 0x00802870 [decomp]`: scale `0.7 / 1.4`, then `ceil`).
    #[must_use]
    pub fn cells(&self) -> (i32, std::ops::Range<i32>) {
        let half = |v: i32| v.div_euclid(2) + v.rem_euclid(2);
        let x = half(self.x);
        (half(self.z), x..x + half(self.len))
    }
}

/// The rows of a footprint centred on `at`: the **stand-in** rectangle of the record's two floats
/// (first along `x`, second along `z`), every node it touches.
#[must_use]
pub fn rows(at: [f32; 2], footprint: (f32, f32)) -> Vec<Row> {
    let span = |centre: f32, size: f32| {
        let lo = ((centre - size / 2.0) / NODE).floor() as i32;
        let hi = ((centre + size / 2.0) / NODE).ceil() as i32;
        (lo, hi.max(lo + 1))
    };
    let (x0, x1) = span(at[0], footprint.0);
    let (z0, z1) = span(at[1], footprint.1);
    (z0..z1)
        .map(|z| Row {
            z,
            x: x0,
            len: x1 - x0,
        })
        .collect()
}

fn inside(rows: &[Row], at: [f32; 2]) -> bool {
    rows.iter().any(|row| {
        let (lo, hi) = row.bounds();
        at[0] >= lo[0] && at[0] <= hi[0] && at[1] >= lo[1] && at[1] <= hi[1]
    })
}

/// Is `at` within `radius` of some row box on each axis (`src: 0x0051F420 [decomp]`)?
fn within(rows: &[Row], at: [f32; 2], radius: f32) -> bool {
    rows.iter().any(|row| {
        let (lo, hi) = row.bounds();
        at[0] >= lo[0] - radius
            && at[0] <= hi[0] + radius
            && at[1] >= lo[1] - radius
            && at[1] <= hi[1] + radius
    })
}

fn overlap(a: &[Row], b: &[Row]) -> bool {
    a.iter().any(|row| {
        b.iter().any(|other| {
            row.z == other.z && row.x < other.x + other.len && other.x < row.x + row.len
        })
    })
}

impl World {
    /// The map's no-build areas (chunk `1021`).
    #[must_use]
    pub fn no_build_areas(&self) -> &[NoBuild] {
        &self.obstacles.areas
    }

    /// Why a building of `footprint` may not be placed at `at` by `player` (`SF2-RTS-PLACE`), or
    /// `None` when the site is clear.
    #[must_use]
    pub fn site_refusal(
        &self,
        player: &str,
        at: [f32; 2],
        footprint: (f32, f32),
    ) -> Option<Refusal> {
        if at[0] - footprint.0 / 2.0 < 0.0 || at[1] - footprint.1 / 2.0 < 0.0 {
            return Some(Refusal::BadSite);
        }
        let rows = rows(at, footprint);
        for row in &rows {
            let (z, xs) = row.cells();
            for x in xs {
                let (Ok(x), Ok(z)) = (u32::try_from(x), u32::try_from(z)) else {
                    return Some(Refusal::BadSite);
                };
                match self.flag_at(x, z) {
                    None => return Some(Refusal::BadSite),
                    Some(flags) if flags & FLAG_WATER != 0 => return Some(Refusal::BadSite),
                    Some(_) => {}
                }
            }
        }
        if self
            .obstacles
            .areas
            .iter()
            .any(|area| within(&rows, area.at, area.extent))
        {
            return Some(Refusal::NoBuildArea);
        }
        if self.site_occupied(player, &rows) {
            return Some(Refusal::SiteOccupied);
        }
        None
    }

    fn site_occupied(&self, player: &str, rows_: &[Row]) -> bool {
        if self
            .economy
            .deposits
            .iter()
            .any(|node| node.remaining > 0 && inside(rows_, node.at))
        {
            return true;
        }
        let tables = self.economy.tables.as_deref();
        self.entities.iter().any(|entity| {
            let at = [entity.position[0], entity.position[2]];
            let loot = || self.loot.aspect(entity.id).is_some();
            match entity.class {
                EntityClass::Building => {
                    entity.alive
                        && entity.rts
                        && tables
                            .and_then(|t| t.building(u16::try_from(entity.kind).unwrap_or(0)))
                            .is_some_and(|info| overlap(rows_, &rows(at, info.footprint)))
                }
                EntityClass::Figure => {
                    inside(rows_, at)
                        && (loot()
                            || (entity.alive
                                && self.figure_phase(entity.id) == Phase::Alive
                                && entity.owner.as_deref() != Some(player)))
                }
                EntityClass::Object => {
                    entity.alive
                        && inside(rows_, at)
                        && (loot() || self.obstacles.objects.contains(&entity.id))
                }
                _ => false,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn the_rectangle_covers_every_node_it_touches() {
        let rows = rows([10.0, 20.0], (3.0, 5.0));
        // x: 8.5 .. 11.5 -> nodes 12 .. 17; z: 17.5 .. 22.5 -> lines 25 .. 33.
        assert_eq!(rows.len(), 8);
        assert_eq!(
            rows[0],
            Row {
                z: 25,
                x: 12,
                len: 5
            }
        );
        assert!(inside(&rows, [10.0, 20.0]));
        assert!(!inside(&rows, [13.0, 20.0]));
    }

    #[test]
    fn a_node_row_reads_the_cells_the_engine_reads() {
        let row = Row {
            z: 25,
            x: 12,
            len: 5,
        };
        assert_eq!(row.cells(), (13, 6..9));
    }

    #[test]
    fn a_no_build_sphere_reaches_per_axis() {
        let rows = rows([10.0, 10.0], (1.4, 1.4));
        assert!(within(&rows, [30.0, 30.0], 20.0));
        assert!(!within(&rows, [32.0, 10.0], 20.0));
    }

    #[test]
    fn footprints_overlap_by_node() {
        let a = rows([10.0, 10.0], (3.0, 3.0));
        assert!(overlap(&a, &rows([12.0, 10.0], (3.0, 3.0))));
        assert!(!overlap(&a, &rows([20.0, 10.0], (3.0, 3.0))));
    }
}
