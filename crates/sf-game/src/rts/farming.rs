// SPDX-License-Identifier: GPL-3.0-or-later
//! The farmers and their fields (RTS-01-23): a farm's workers sow fields on the farmable cells
//! around it, the fields grow, and a ripe one is harvested and its grain (mushrooms for the dark
//! elves) carried to a food store or home, where it is delivered as food.
//!
//! Read from the handlers: wait 0x006E9070 (82), sow 0x006E8ED0 (85), check harvest 0x006E8CD0
//! (65), harvest 0x006E8E00 (90), the walk to deliver 0x006DF810, drop 0x006E8B40 (64); the
//! fields: add 0x006C0180, list 0x0071CE40, growth 0x006BE810, removal 0x006BFAB0; the tile
//! table's cultivation bits 0x0074F780 from the terrain rows (chunk 2032).

use crate::buildings::engine_distance;
use crate::figure::Cell;
use crate::job::JobTarget;
use crate::map::cell_flags as cf;
use crate::rts::economy::{food_store, jobs};
use crate::rts::goods::good;
use crate::rts::objects::ResourceObject;
use crate::rts::workers::object_target;
use crate::world::World;

/// The wheat field a farmer sows (`kGdObjGrpWheat`, 0x006E9070 / 0x006E8ED0), and the dark
/// elves' mushroom field.
pub const WHEAT_FIELD: u16 = 0x300;
pub const MUSHROOM_FIELD: u16 = 0x302;
/// A farmer looks for ripe fields within this distance of its farm (0x006E9070: the area query
/// 0x007195D0 with 8).
pub const FIELD_RADIUS: u16 = 8;
/// A field is ripe while its size (x-data 7) is above 74 and below 101 (0x006E9070,
/// 0x006E8CD0: `0x4A <` and `< 0x65`).
pub const RIPE: std::ops::RangeInclusive<u8> = 75..=100;
/// The fields grow by one every this many steps (0x006BE810: step `% 0x3C`).
pub const FIELD_PERIOD: u64 = 60;
/// A field that grows to this size is removed (0x006BE810: `< 0x79` kept).
pub const FIELD_GONE: u8 = 121;
/// Where in the engine's offset table a farmer starts to look for a cell to sow (0x006E9070:
/// x-data `0x0F`, 0x18 when unset): the last cell of the 5 x 5 square around the farm.
pub const SOW_START: u16 = 0x18;
/// How many cells of the offset table one wait tries (0x006E9070: 0x32).
pub const SOW_TRIES: u16 = 50;
/// A farmer starts over when the cell it tried last is this many rings out (0x006E9070: the
/// table entry's ring `< 9` kept, else the start is `0x18 + 1`).
pub const SOW_RINGS: u16 = 9;
/// The strokes of the sowing and of the harvest (0x006E8ED0, 0x006E8E00: x-data 5 counted up
/// to 2).
pub const FARM_STROKES: u8 = 2;
/// The farmer walks back to a standing place within this many rings of its farm after sowing
/// (0x006E8ED0: 0x0074EAE0 with rings 0..=0xA).
pub const HOME_RINGS: u16 = 10;
/// The tool columns of the farmer (0x006E9070): 7 to harvest, 13 to sow.
const HARVEST_TOOL: usize = 7;
const SOW_TOOL: usize = 0x0D;

/// The field a farmer of `race` sows: mushrooms for the dark elves (6), else wheat.
pub fn field_kind(race: u8) -> u16 {
    if race == 6 {
        MUSHROOM_FIELD
    } else {
        WHEAT_FIELD
    }
}

/// The good a farmer of `race` harvests: grain (9) for the humans, mushrooms (15) for the dark
/// elves, nothing for the others (0x006E8E00).
pub fn harvest_good(race: u8) -> u8 {
    match race {
        1 => good::GRAIN,
        6 => good::MUSHROOM,
        _ => 0,
    }
}

impl World {
    /// The cultivation bits of a tile (its table byte 11, 0x0074F780): the map's own bits
    /// with, from the terrain rows (chunk 2032) of the tile's terrain `t` (the tile id, or
    /// `id - 0xDF` for the edge tiles from 0xE0): `t`'s bits when the tile blends nothing
    /// (byte 4 zero); else those of `t` and the terrain in its slot B (byte 1 of `t`'s entry),
    /// and with a slot C (byte 5 non-zero) the one in it (byte 2) too, when the weights
    /// (bytes 3, 4, 5 of the tile) of the terrains that have bits sum above 126.
    pub fn cultivation(&self, tile: u8) -> u8 {
        let entry = self.grid.tile(tile).bytes;
        let t = if tile < 0xE0 { tile } else { tile - 0xDF };
        let source = self.grid.tile(t).bytes;
        let bits_of = |id: u8| {
            self.rts
                .catalog
                .as_ref()
                .and_then(|c| c.terrain.get(&u16::from(id)).copied())
                .map_or(0, |(_, bits)| bits)
        };
        let weight = |bits: u8, w: u8| if bits != 0 { u16::from(w) } else { 0 };
        let mut bits = entry[11];
        let c = bits_of(t);
        if entry[4] == 0 {
            return bits | c;
        }
        let d = bits_of(source[1]);
        let (mut sum, mut all) = (weight(c, entry[3]) + weight(d, entry[4]), c | d);
        if entry[5] != 0 {
            let e = bits_of(source[2]);
            sum += weight(e, entry[5]);
            all |= e;
        }
        if sum > 126 {
            bits |= all;
        }
        bits
    }

    /// Whether a farmer can sow on a cell: the cultivation bit 0 of its tile (0x006E9070).
    pub fn farmable(&self, cell: Cell) -> bool {
        self.grid
            .cell(cell)
            .is_some_and(|c| self.cultivation(c.tile) & 1 != 0)
    }

    /// The free test of a cell to sow (0x0074DD60 with ring 0): in the map, no building,
    /// building field, block, figure, work mark or object on it and no figure standing there.
    fn sow_cell_free(&self, cell: Cell) -> bool {
        let Some(c) = self.grid.cell(cell) else {
            return false;
        };
        let taken =
            cf::BUILDING | cf::BUILDING_FIELD | cf::BLOCKED | cf::FIGURE | cf::WORK | cf::OBJECT;
        c.flags & taken == 0
            && !self.rts.marked.contains(&cell)
            && !self.rts.objects.resources.values().any(|o| o.cell == cell)
            && !self.figures().any(|(_, f)| {
                !f.is_free()
                    && !f.has_flag(crate::figure::figure_flags::RESERVED_ONLY)
                    && f.cell == cell
            })
    }

    /// Sow a field (0x006C0180 -> 0x006C0260): an object of `kind` at the allocator's next id on
    /// the cell, size 1 (x-data 7), entered into the field list (0x0071CE40). None when the
    /// cell's anchor holds an object already.
    pub fn sow_field(&mut self, kind: u16, cell: Cell) -> Option<u16> {
        if self.grid.flags(cell) & cf::OBJECT != 0
            || self.rts.objects.resources.values().any(|o| o.cell == cell)
        {
            return None;
        }
        let id = self.rts.objects.allocate()?;
        let amount = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.object_amount.get(&kind).copied())
            .unwrap_or(0);
        let mut field = ResourceObject::placed(kind, cell, 0, amount);
        field.size = 1;
        self.rts.objects.resources.insert(id, field);
        // The sow is the object add 0x006C0260's: the field stands in the object table as a row
        // with the deposit, so a save carries both and `ObjectExistXY` finds it.
        self.map_objects.place_at(
            id,
            crate::objects::MapObject {
                id,
                kind,
                cell,
                angle: 0,
                script_id: 0,
                xdata: std::collections::BTreeMap::new(),
                dialog: false,
            },
        );
        if let Some(catalog) = self.rts.footprints.clone() {
            crate::footprint::add_object(&mut self.grid, &catalog, cell, kind, 0);
        } else {
            self.grid.or_flags(cell, cf::OBJECT);
        }
        self.blocking_changed(cell, cell);
        self.rts.objects.fields.push(id);
        Some(id)
    }

    /// The fields' growth (0x006BE810), in the object tool box after the slot timers: every
    /// [`FIELD_PERIOD`] steps each field of the list, in order, grows by one; one that reaches
    /// [`FIELD_GONE`] is removed (0x006BFAB0 -> 0x006BFC50) and leaves the list.
    pub(crate) fn field_pass(&mut self) {
        if !self.tick.is_multiple_of(FIELD_PERIOD) {
            return;
        }
        let mut i = 0;
        while let Some(&id) = self.rts.objects.fields.get(i) {
            let grown = match self.rts.objects.resources.get_mut(&id) {
                Some(o) => {
                    o.size = o.size.saturating_add(1);
                    o.size >= FIELD_GONE
                }
                None => true,
            };
            if grown {
                self.remove_field(id);
                self.rts.objects.fields.remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// A field leaves the world: out of the table, its anchor free (0x006BFAB0 -> 0x006BFC50,
    /// which frees the object's row as well).
    fn remove_field(&mut self, id: u16) {
        let Some(o) = self.rts.objects.remove(id) else {
            return;
        };
        self.map_objects.remove_row(id);
        self.rts.reserved.remove(&id);
        if let Some(c) = self.grid.cell(o.cell).copied() {
            let flags = c.flags & !(cf::OBJECT | cf::BLOCKED);
            self.grid.set_dynamic(o.cell, flags, c.sector, c.path_bits);
            self.blocking_changed(o.cell, o.cell);
        }
    }

    /// The farmer's wait (82, 0x006E9070, every 5400 ms). While its farm stands: the nearest
    /// ripe field of its kind within [`FIELD_RADIUS`] of the farm (the engine's estimate from
    /// the farm), in the farmer's sector, that no farmer chose, is chosen, its cell marked
    /// (`0x100`) and the farmer walks onto it (89, the harvest tool in hand). Else it sows: from
    /// its place in the offset table ([`SOW_START`] when unset) it tries [`SOW_TRIES`] cells
    /// around the farm for a free,
    /// farmable cell in its sector; the place after the one tried last is kept unless that one
    /// lies [`SOW_RINGS`] or more rings out (then [`SOW_START`] + 1); a cell found is marked and
    /// the farmer walks there (84, the sowing tool in hand). Nothing: it waits again.
    pub(crate) fn farmer_wait(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (building, race, me) = (f.building, f.race, f.cell);
        let Some(farm) = self.rts.records.get(&building).map(|r| r.cell) else {
            self.civilian_idle(index);
            return;
        };
        if !self.building_stands(building) {
            self.rearm(index);
            return;
        }
        let kind = field_kind(self.engine_race(race));
        let sector = self.grid.sector(me);
        let mut best: Option<(u16, u16)> = None;
        for (&id, o) in &self.rts.objects.resources {
            if o.kind != kind
                || !RIPE.contains(&o.size)
                || self.rts.reserved.contains(&id)
                || self.grid.sector(o.cell) != sector
            {
                continue;
            }
            let d = engine_distance(farm, o.cell);
            if d > FIELD_RADIUS || best.is_some_and(|(bd, _)| bd <= d) {
                continue;
            }
            best = Some((d, id));
        }
        if let Some((_, field)) = best {
            let to = self
                .rts
                .objects
                .resources
                .get(&field)
                .map_or(me, |o| o.cell);
            self.rts.reserved.insert(field);
            let d = self.rts.workers.entry(index).or_default();
            d.target = field;
            d.ring = 0;
            // The chosen field's cell takes the work mark (0x006E9070: `*cell |= 0x100`), the
            // same flag the sow search sets; the harvest (0x006E8E00) clears it. It is part of
            // the cell array, so a save carries it and a load rebuilds the world's set from it.
            self.mark_work(to);
            let flags = self.walk_flags(index);
            self.enter(
                index,
                jobs::FARMER_WALK_TO_HARVEST,
                flags,
                object_target(field),
                to,
                0,
                0,
            );
            self.hold_tools(index, HARVEST_TOOL, 0);
            return;
        }
        let start = match self.rts.workers.get(&index).map_or(0, |d| d.ring) {
            0 => SOW_START,
            n => n,
        };
        let spiral = crate::spells::spiral();
        let entry = |k: u16| spiral.get(usize::from(k)).copied().unwrap_or((0, 0));
        let side = i32::from(self.grid.size());
        let mut found = None;
        let mut tried = 0u16;
        while tried < SOW_TRIES {
            let (dx, dy) = entry(start + tried);
            let (x, y) = (
                i32::from(farm.x) + i32::from(dx),
                i32::from(farm.y) + i32::from(dy),
            );
            if (0..side).contains(&x) && (0..side).contains(&y) {
                let cell = Cell::new(x as u16, y as u16);
                if self.sow_cell_free(cell)
                    && self.farmable(cell)
                    && self.grid.sector(cell) == sector
                {
                    found = Some(cell);
                    break;
                }
            }
            tried += 1;
        }
        let (dx, dy) = entry(start + tried);
        let ring = dx.unsigned_abs().max(dy.unsigned_abs());
        let next = if ring >= SOW_RINGS {
            SOW_START + 1
        } else if tried == 0 {
            start + 1
        } else {
            start + tried
        };
        let Some(cell) = found else {
            self.rts.workers.entry(index).or_default().ring = next;
            self.rearm(index);
            return;
        };
        // The walk to sow leaves the wait's x-data group, and the place goes with it (0x006DF6E0).
        let d = self.rts.workers.entry(index).or_default();
        d.ring = 0;
        d.area = cell;
        self.mark_work(cell);
        let flags = self.walk_flags(index);
        self.enter(
            index,
            jobs::FARMER_WALK_TO_SOW,
            flags,
            JobTarget::default(),
            cell,
            0,
            0,
        );
        self.hold_tools(index, SOW_TOOL, 0);
    }

    /// The sowing (85, 0x006E8ED0, two strokes of 5400 ms): a field of the farmer's kind is
    /// sown on its cell, the cell's mark is cleared, and the farmer walks back to a standing
    /// place by its farm (86).
    pub(crate) fn farmer_sow(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (race, cell, building) = (f.race, f.cell, f.building);
        let d = self.rts.workers.entry(index).or_default();
        d.phase = d.phase.saturating_add(1);
        if d.phase < FARM_STROKES {
            self.rearm(index);
            return;
        }
        d.phase = 0;
        self.sow_field(field_kind(self.engine_race(race)), cell);
        self.unmark_work(cell);
        let farm = self.rts.records.get(&building).map(|r| r.cell);
        let home = farm.and_then(|c| self.standing_place(index, c, HOME_RINGS, true));
        match home {
            Some(to) => {
                let flags = self.walk_flags(index);
                self.enter(
                    index,
                    jobs::FARMER_WALK_HOME_SOW,
                    flags,
                    JobTarget::default(),
                    to,
                    0,
                    0,
                );
            }
            None => self.enter_timed(index, jobs::FARMER_WAIT, JobTarget::default()),
        }
    }

    /// The arrival on a field (65, 0x006E8CD0): a ripe field of the farmer's kind on its cell is
    /// harvested (90), else the farmer waits again (82). The chosen field's work mark stays when
    /// no field is there (0x006E8CD0 clears nothing; the next harvest of that cell clears it,
    /// 0x006E8E00).
    pub(crate) fn farmer_check_harvest(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (race, cell) = (f.race, f.cell);
        let kind = field_kind(self.engine_race(race));
        let ripe = self
            .rts
            .objects
            .resources
            .iter()
            .find(|(_, o)| o.cell == cell)
            .filter(|(_, o)| o.kind == kind && RIPE.contains(&o.size))
            .map(|(id, _)| *id);
        match ripe {
            Some(field) => {
                self.rts.workers.entry(index).or_default().phase = 0;
                self.enter_timed(index, jobs::FARMER_HARVEST, object_target(field));
            }
            None => {
                let target = self.rts.workers.get(&index).map_or(0, |d| d.target);
                self.rts.reserved.remove(&target);
                self.enter_timed(index, jobs::FARMER_WAIT, JobTarget::default());
            }
        }
    }

    /// The harvest (90, 0x006E8E00, two strokes of 4800 ms): the field's mark is cleared (the
    /// field stays and goes on growing), the farmer carries its race's good and walks to a food
    /// store ([`food_store`] within [`crate::rts::economy::STORE_RADIUS`] of the farm, 22) or home (91).
    pub(crate) fn farmer_harvest(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (engine_race, cell) = (self.engine_race(f.race), f.cell);
        let d = self.rts.workers.entry(index).or_default();
        d.phase = d.phase.saturating_add(1);
        if d.phase < FARM_STROKES {
            self.rearm(index);
            return;
        }
        d.phase = 0;
        let field = d.target;
        self.rts.reserved.remove(&field);
        // The harvest clears the chosen field's work mark (0x006E8E00: `*cell &= 0xfeff`); the
        // farmer stands on the field's cell from the walk (89).
        self.unmark_work(cell);
        if let Some(f) = self.figure_mut(index) {
            f.good = harvest_good(engine_race);
        }
        if !self.farmer_carry(index) {
            // Draft: with its farm gone the engine leaves the farmer in the harvest job.
            self.civilian_idle(index);
        }
    }

    /// The farmer's walk with its harvest (0x006DF810): a food store of its race within
    /// [`crate::rts::economy::STORE_RADIUS`] of the farm (22), else home (91) while the farm has
    /// life; `false` when there is nowhere to go.
    pub(crate) fn farmer_carry(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        let (race, owner, building) = (f.race, f.owner, f.building);
        let engine_race = self.engine_race(race);
        let farm = self.rts.records.get(&building).map(|r| r.cell);
        let store = farm.and_then(|c| {
            food_store(engine_race)
                .filter(|k| matches!(*k, 8 | 0x5B))
                .and_then(|k| self.store_near(c, self.faction_building(race, k), owner))
        });
        if let Some(store) = store {
            if self.walk_to_building(index, jobs::FARMER_WALK_TO_STORE, store) {
                self.rts.workers.entry(index).or_default().deliver_to = store;
                return true;
            }
        }
        let alive = self
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.health != 0);
        if alive && self.walk_to_building(index, jobs::FARMER_WALK_HOME_HARVEST, building) {
            self.rts.workers.entry(index).or_default().deliver_to = building;
            return true;
        }
        self.rts.workers.entry(index).or_default().deliver_to = 0;
        false
    }

    /// The drop (64, 0x006E8B40): the store or farm walked to gets a load and the owner 10
    /// food; then the wait (82).
    pub(crate) fn farmer_drop(&mut self, index: u16) {
        self.food_drop(index);
        self.enter_timed(index, jobs::FARMER_WAIT, JobTarget::default());
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::unwrap_used, clippy::expect_used)]
    fn a_sown_field_stands_in_the_object_table_and_leaves_it_when_it_is_removed() {
        // 0x006C0180 sows through the object add 0x006C0260, so the field is one object: a row
        // at the allocator's id with the deposit; 0x006BFAB0 removes it through 0x006BFC50 and
        // the row leaves with it.
        let mut w = World::new(
            crate::map::MapGrid::flat(32),
            crate::job::JobTable::from_millis(&[]),
        );
        let id = w.sow_field(0x300, Cell::new(5, 6)).expect("a free cell");
        let row = w.map_objects.object(id).expect("the field's row");
        assert_eq!((row.kind, row.cell), (0x300, Cell::new(5, 6)));
        assert!(w.map_objects.exists(Cell::new(5, 6), 0x300));
        w.rts.objects.resources.get_mut(&id).unwrap().size = FIELD_GONE;
        w.field_pass();
        assert!(
            w.map_objects.object(id).is_none(),
            "the row left with the field"
        );
        assert!(w.map_objects.at(Cell::new(5, 6)).is_none());
        assert!(!w.rts.objects.resources.contains_key(&id));
    }

    #[test]
    fn the_sowing_starts_at_the_square_s_last_corner() {
        // The offset table's entry 0x18 is the last corner of the 5 x 5 square; 0x19 begins
        // the third ring.
        let s = crate::spells::spiral();
        assert_eq!(s[usize::from(SOW_START)], (2, -2));
        let ring = |k: usize| s[k].0.unsigned_abs().max(s[k].1.unsigned_abs());
        assert_eq!(ring(25), 3);
        assert_eq!(field_kind(6), MUSHROOM_FIELD);
        assert_eq!(harvest_good(1), good::GRAIN);
        assert_eq!(harvest_good(3), 0);
    }
}
