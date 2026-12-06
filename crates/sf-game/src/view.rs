// SPDX-License-Identifier: GPL-3.0-or-later
//! SpellForce 1's world answers the `sf-view` traits (the renderer, the UI and the AI read worlds
//! through them). Every method delegates to an accessor that exists already; nothing here adds a
//! rule, so what the SpellForce 1 renderer draws does not change.
//!
//! The traits live in `sf-view`, the types here, so the impls are legal (orphan rule).
//! Where a type also has an inherent method of the same name (`World::figures`,
//! `World::engine_building`, `FogOfWar::state`), callers keep resolving to the inherent one.

use std::collections::BTreeMap;

use sf_view::{
    AnimPhase, AnimState, BuildingSnap, DepositSnap, DrawFigure, DrawFlag, FogView, FootprintMask,
    ModelKey, MonumentSnap, Motion, PlacedSnap, PlacedView, RenderWorld, TerrainView, CELL_SIZE,
    HEIGHT_UNIT,
};

use crate::figure::{figure_flags, Cell, Figure};
use crate::fog::{FogOfWar, FogState};
use crate::rts::workers::jobs::BUILDER_BUILD;
use crate::world::World;

impl TerrainView for World {
    fn width(&self) -> u16 {
        self.grid.size()
    }

    fn depth(&self) -> u16 {
        self.grid.size()
    }

    fn size(&self) -> u16 {
        self.grid.size()
    }

    fn contains(&self, c: Cell) -> bool {
        self.grid.cell(c).is_some()
    }

    fn height(&self, c: Cell) -> u16 {
        self.grid.height(c)
    }

    /// The cell's raw height step (the cell `(x, z)` falls in), in world units. The drawn
    /// ground (the mesh's triangles) is `sf-render`'s own `terrain_height_at`.
    fn ground_at(&self, x: f32, z: f32) -> f32 {
        let side = self.grid.size();
        if side == 0 {
            return 0.0;
        }
        let max = f32::from(side - 1);
        let (gx, gz) = (
            (x / CELL_SIZE).clamp(0.0, max),
            (z / CELL_SIZE).clamp(0.0, max),
        );
        let cell = Cell::new(gx.floor() as u16, gz.floor() as u16);
        f32::from(self.grid.height(cell)) * HEIGHT_UNIT
    }

    fn flags(&self, c: Cell) -> u16 {
        self.grid.flags(c)
    }

    fn tile(&self, c: Cell) -> u16 {
        self.grid.cell(c).map_or(0, |s| u16::from(s.tile))
    }
}

/// A rectangle test in world units on a cell's centre position `(x, z)`.
fn in_rect(p: [f32; 3], min: [f32; 2], max: [f32; 2]) -> bool {
    p[0] >= min[0] && p[0] <= max[0] && p[2] >= min[1] && p[2] <= max[1]
}

impl PlacedView for World {
    fn buildings(&self) -> impl Iterator<Item = BuildingSnap> + '_ {
        // The figures on the build stroke, per building: the rule the construction dust used to
        // read from the job id in the renderer.
        let mut builders: BTreeMap<u16, u16> = BTreeMap::new();
        for (_, f) in self.figures() {
            if f.job.id == BUILDER_BUILD {
                *builders.entry(f.building).or_insert(0) += 1;
            }
        }
        self.rts.records.iter().map(move |(id, r)| BuildingSnap {
            id: u32::from(*id),
            kind: u32::from(r.kind),
            cell: r.cell,
            angle: r.angle,
            owner: r.owner,
            flags: r.flags,
            health: r.health,
            race: r.race,
            being_built: builders.contains_key(id),
            builders: builders.get(id).copied().unwrap_or(0),
            workers: r.workers,
            max_health: r.life_current_max,
        })
    }

    fn deposits(&self) -> impl Iterator<Item = DepositSnap> + '_ {
        self.rts
            .objects
            .resources
            .iter()
            .map(|(id, o)| deposit_snap(*id, o))
    }

    fn monuments(&self) -> impl Iterator<Item = MonumentSnap> + '_ {
        self.rts.monuments.iter().map(|(id, m)| MonumentSnap {
            id: u32::from(*id),
            kind: u32::from(m.kind),
            cell: m.cell,
            angle: m.angle,
            owner: m.owner,
            race: self.monument_slot_race(m),
            producing: !m.queue.is_empty(),
            active: m.progress != 0,
            summoning: matches!(
                m.queue.front().map(|p| p.item),
                Some(crate::rts::monument::ProductionItem::Hero(_))
            ),
        })
    }

    fn deposit_at(&self, c: Cell) -> Option<DepositSnap> {
        self.rts
            .objects
            .deposit_at(c)
            .map(|(id, o)| deposit_snap(id, o))
    }

    /// SpellForce 1 places things on cells: the deposits and the specials, at their cell centre.
    fn objects_in(&self, min: [f32; 2], max: [f32; 2]) -> impl Iterator<Item = PlacedSnap> + '_ {
        let objects = &self.rts.objects;
        let deposits = objects
            .resources
            .iter()
            .map(|(id, o)| (u32::from(*id), u32::from(o.kind), o.cell, o.angle));
        let specials = objects
            .specials
            .iter()
            .map(|s| (u32::from(s.id), u32::from(s.kind), s.cell, s.angle));
        deposits
            .chain(specials)
            .map(|(id, kind, cell, angle)| PlacedSnap {
                id,
                kind,
                position: [
                    f32::from(cell.x) * CELL_SIZE,
                    f32::from(self.grid.height(cell)) * HEIGHT_UNIT,
                    f32::from(cell.y) * CELL_SIZE,
                ],
                rotation: f32::from(angle).to_radians(),
                scale: 1.0,
            })
            .filter(move |p| in_rect(p.position, min, max))
    }

    fn footprint_of(&self, kind: u32, angle: u16) -> Option<FootprintMask> {
        let kind = u16::try_from(kind).ok()?;
        let shape = self.rts.footprints.as_ref()?.objects.get(&kind)?;
        // A kind with no outline covers nothing (the renderer keeps the model's own extent).
        if shape.outline_count == 0 {
            return None;
        }
        Some(FootprintMask::Grid(shape.mask(angle).cells().collect()))
    }

    fn building_footprint_of(&self, kind: u32, angle: u16) -> Option<FootprintMask> {
        let kind = u8::try_from(kind).ok()?;
        let shape = self.rts.footprints.as_ref()?.buildings.get(&kind)?;
        Some(FootprintMask::Grid(shape.mask(angle).cells().collect()))
    }

    fn unlisted_deposit_amount(&self, kind: u32) -> Option<u16> {
        if !self.rts.objects.used.is_empty() {
            return None;
        }
        Some(
            self.rts
                .catalog
                .as_ref()
                .and_then(|c| {
                    u16::try_from(kind)
                        .ok()
                        .and_then(|k| c.object_amount.get(&k).copied())
                })
                .unwrap_or(0),
        )
    }

    fn demolition_due(&self, id: u32) -> Option<u64> {
        self.rts.falling.get(&u16::try_from(id).ok()?).copied()
    }

    fn building_mesh_offset(&self, kind: u32, angle: u16) -> (f32, f32) {
        u8::try_from(kind)
            .ok()
            .and_then(|k| self.rts.footprints.as_ref()?.buildings.get(&k))
            .filter(|s| s.valid)
            .map_or((0.0, 0.0), |s| s.mesh_offset(angle))
    }
}

fn deposit_snap(id: u16, o: &crate::rts::objects::ResourceObject) -> DepositSnap {
    DepositSnap {
        id: u32::from(id),
        kind: u32::from(o.kind),
        cell: o.cell,
        angle: o.angle,
        amount: o.amount,
        used: o.amount == 0,
        size: o.size,
    }
}

impl FogView for FogOfWar {
    fn state(&self, c: Cell) -> FogState {
        FogOfWar::state(self, c.x, c.y)
    }

    fn light_plane(&self) -> Vec<u8> {
        FogOfWar::light_plane(self)
    }
}

impl DrawFigure for Figure {
    fn owner(&self) -> u16 {
        self.owner
    }

    fn cell(&self) -> Cell {
        self.cell
    }

    fn direction(&self) -> crate::Direction {
        self.direction
    }

    /// The step in progress; `to` is the figure's destination cell.
    fn motion(&self) -> Motion {
        Motion {
            countdown: self.countdown,
            anim_length: self.anim_length,
            from: self.cell,
            to: self.destination,
        }
    }

    /// The record's size word in percent, 1.0 when unset, clamped to the engine's `[0.5, 2.0]`
    /// (the figure record's `scale` doc). The SpellForce 1 renderer keeps its own `record_scale`
    /// and unit table; this is the plain value for generic code.
    fn scale(&self) -> f32 {
        if self.scale == 0 {
            1.0
        } else {
            (f32::from(self.scale) / 100.0).clamp(0.5, 2.0)
        }
    }

    /// The unit-data id.
    fn model(&self) -> ModelKey {
        ModelKey(u32::from(self.unit_id))
    }

    fn flag(&self, f: DrawFlag) -> bool {
        self.flags & f.bit() != 0
    }

    /// `job` is the job id and `flags` the job record's task byte; SpellForce 1 records neither
    /// start and end ticks nor speed here, so those stay at their defaults (1.0 speed).
    fn anim(&self) -> AnimState {
        let phase = if self.flags & figure_flags::DEAD == 0 {
            AnimPhase::Alive
        } else if self.corpse.is_some() {
            AnimPhase::Corpse
        } else {
            AnimPhase::Dying
        };
        AnimState {
            job: self.job.id.0,
            phase,
            flags: u32::from(self.job.task),
            ..AnimState::default()
        }
    }
}

impl RenderWorld for World {
    type Fig = Figure;

    fn tick(&self) -> u64 {
        self.tick
    }

    fn figures(&self) -> impl Iterator<Item = (u16, &Figure)> + '_ {
        World::figures(self)
    }

    fn fog(&self, seat: u16) -> Option<&dyn FogView> {
        self.visibility.seat(seat).map(|f| f as &dyn FogView)
    }

    fn body_colour(&self, owner: u16) -> u8 {
        World::body_colour(self, owner)
    }

    fn engine_building(&self, kind: u8) -> u16 {
        u16::from(World::engine_building(self, kind))
    }

    fn engine_race(&self, race: u8) -> u8 {
        World::engine_race(self, race)
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use std::any::TypeId;

    fn same<A: 'static, B: 'static>() -> bool {
        TypeId::of::<A>() == TypeId::of::<B>()
    }

    /// The moved vocabulary is the one `sf-view` holds, at every old path.
    #[test]
    fn the_reexports_are_the_moved_types() {
        assert!(same::<crate::Cell, sf_view::Cell>());
        assert!(same::<crate::figure::Cell, sf_view::Cell>());
        assert!(same::<crate::Direction, sf_view::Direction>());
        assert!(same::<crate::direction::Direction, sf_view::Direction>());
        assert!(same::<crate::Standing, sf_view::Standing>());
        assert!(same::<crate::battle::Standing, sf_view::Standing>());
        assert!(same::<crate::fog::FogState, sf_view::FogState>());
        assert!(same::<crate::daytime::FixedTime, sf_view::FixedTime>());
        assert_eq!(crate::TICKS_PER_SECOND, sf_view::TICKS_PER_SECOND);
        assert_eq!(crate::daytime::DAY_TICKS, sf_view::DAY_TICKS);
        assert_eq!(crate::daytime::DAY_OFFSET, sf_view::DAY_OFFSET);
        assert_eq!(crate::buildings::NO_OWNER, sf_view::NO_OWNER);
        assert_eq!(
            crate::formation::kind::BLOCK,
            sf_view::formation::kind::BLOCK
        );
    }

    /// The normalised bits equal SpellForce 1's own.
    #[test]
    fn the_flag_bits_equal_the_sf1_constants() {
        use crate::map::cell_flags as cf;
        use crate::rts::construction::building_flags as bf;
        assert_eq!(sf_view::cell_flags::WATER, cf::WATER);
        assert_eq!(sf_view::cell_flags::BLOCKED, cf::BLOCKED);
        assert_eq!(sf_view::building_flags::COMPLETE, bf::COMPLETE);
        assert_eq!(sf_view::building_flags::STANDING, bf::STANDING);
        assert_eq!(sf_view::building_flags::WORKING, bf::WORKING);
        assert_eq!(DrawFlag::Female.bit(), figure_flags::FEMALE);
        assert_eq!(DrawFlag::Retreating.bit(), figure_flags::RETREATING);
        assert_eq!(DrawFlag::Talking.bit(), figure_flags::IS_TALKING);
        assert_eq!(
            DrawFlag::ActiveDialog.bit(),
            figure_flags::CUR_ACTIVE_DIALOG
        );
        assert_eq!(DrawFlag::Dead.bit(), figure_flags::DEAD);
        assert_eq!(DrawFlag::Frozen.bit(), figure_flags::FREEZED);
    }

    fn corpus_map() -> Option<std::path::PathBuf> {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>, depth: u8) {
            if depth > 4 {
                return;
            }
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out, depth + 1);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("map")) {
                    out.push(p);
                }
            }
        }
        let root = std::path::PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS")?);
        let mut out = Vec::new();
        walk(&root.join("map"), &mut out, 0);
        out.sort();
        out.into_iter().next()
    }

    /// An SF1 world answers the view traits exactly as `world.grid` / `world.rts` do, on one
    /// corpus map (skipped without the corpus).
    #[test]
    fn a_world_answers_the_view_as_its_grid_and_rts_do() {
        let Some(path) = corpus_map() else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let Ok(doc) = sf_map::MapDocument::load(&path) else {
            return;
        };
        let Ok(grid) = crate::MapGrid::from_map(&doc) else {
            return;
        };
        let mut world = World::new(grid, crate::JobTable::from_millis(&[]));
        world.rts.records.insert(
            3,
            crate::rts::construction::BuildingRecord {
                cell: Cell::new(10, 12),
                owner: 1,
                kind: 7,
                race: 2,
                flags: sf_view::building_flags::COMPLETE,
                health: 90,
                angle: 45,
                ..Default::default()
            },
        );
        let side = world.grid.size();
        assert_eq!(TerrainView::size(&world), side);
        assert_eq!(TerrainView::width(&world), side);
        assert_eq!(TerrainView::depth(&world), side);
        for y in (0..side).step_by(7) {
            for x in (0..side).step_by(7) {
                let c = Cell::new(x, y);
                assert!(TerrainView::contains(&world, c));
                assert_eq!(TerrainView::height(&world, c), world.grid.height(c));
                assert_eq!(TerrainView::flags(&world, c), world.grid.flags(c));
                let tile = world.grid.cell(c).map_or(0, |s| u16::from(s.tile));
                assert_eq!(TerrainView::tile(&world, c), tile);
                assert_eq!(
                    TerrainView::ground_y(&world, c),
                    f32::from(world.grid.height(c)) * HEIGHT_UNIT
                );
            }
        }
        assert!(!TerrainView::contains(&world, Cell::new(side, 0)));
        let b: Vec<BuildingSnap> = PlacedView::buildings(&world).collect();
        assert_eq!(b.len(), world.rts.records.len());
        let r = &world.rts.records[&3];
        assert_eq!(b[0].id, 3);
        assert_eq!(
            (b[0].cell, b[0].owner, b[0].kind, b[0].health, b[0].flags),
            (r.cell, r.owner, u32::from(r.kind), r.health, r.flags)
        );
        assert!(b[0].is_complete());
        assert!(!b[0].being_built);
        assert_eq!(RenderWorld::tick(&world), world.tick);
        assert_eq!(
            RenderWorld::engine_building(&world, 7),
            u16::from(World::engine_building(&world, 7))
        );
        assert!(RenderWorld::fog(&world, 1).is_none() || world.visibility.seat(1).is_some());
    }
}
