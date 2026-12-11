// SPDX-License-Identifier: GPL-3.0-or-later
//! The buildings of the world, as the script conditions see them (SCRIPT-01-T3).
//!
//! The engine keeps a table of up to 1000 buildings (52-byte records, SAVE-01-13). The world only
//! models what a script can ask about: where a building stands (its position cell), who owns it
//! (0 = no player, the NPC side; 0xFFFF = unused slot) and its type (the `BuildingID` byte).
//!
//! `BuildingInRangeCircle` (0x008E7570) walks the building iterator in circle mode (0x007195D0,
//! 0x00718CA0) and holds when one building matches. The circle test is the engine's integer
//! distance estimate `long + short * 13 / 32` over the absolute coordinate differences, compared
//! with `<=` against the range.

use std::collections::BTreeMap;

use crate::figure::Cell;

/// Owner value of an unused building slot.
pub use sf_view::NO_OWNER;

/// One building.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Building {
    /// The building's position (its origin cell).
    pub cell: Cell,
    /// The owning player; 0 for NPC buildings.
    pub owner: u16,
    /// The building type (`BuildingID`, one byte in the record).
    pub kind: u8,
}

/// Which owners a building query accepts: the scripts' `OwnerNpc`, `OwnerPlayer`, `OwnerAll`
/// (`kGdsOwner*`, SCRIPT-01-20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerFilter {
    /// Owner 0 only.
    Npc,
    /// Any owner but 0.
    Player,
    /// Any owner.
    All,
}

impl OwnerFilter {
    /// From the script constant (0 Npc, 1 Player, 2 All). Other values match nothing in the
    /// engine (none of its three branches is taken), which [`OwnerFilter::from_script`] reports
    /// as `None`.
    pub fn from_script(value: u32) -> Option<OwnerFilter> {
        match value {
            0 => Some(OwnerFilter::Npc),
            1 => Some(OwnerFilter::Player),
            2 => Some(OwnerFilter::All),
            _ => None,
        }
    }

    fn accepts(self, owner: u16) -> bool {
        match self {
            OwnerFilter::Npc => owner == 0,
            OwnerFilter::Player => owner != 0,
            OwnerFilter::All => true,
        }
    }
}

/// The engine's distance estimate between two cells: the longer axis plus 13/32 of the shorter
/// (0x00718CA0), truncated to 16 bits as the engine compares it.
pub fn engine_distance(a: Cell, b: Cell) -> u16 {
    let dx = a.x.abs_diff(b.x);
    let dy = a.y.abs_diff(b.y);
    let (long, short) = if dx < dy { (dy, dx) } else { (dx, dy) };
    let d = u32::from(long) + ((u32::from(short) * 13) >> 5);
    (d & 0xFFFF) as u16
}

/// A blow against a building never does less than this (0x00717740: a zero result is raised
/// to 1, so the weakest figure still chips at the strongest wall).
pub const BUILDING_DAMAGE_FLOOR: u16 = 1;

/// Damage a melee blow of `raw` does to a building (0x00717740, the building arm of the swing):
/// `strength_total * (level + 9) * raw / 1000`, at least [`BUILDING_DAMAGE_FLOOR`]. There is no
/// armour term and no hit roll against a building — the weapon roll is all that stands between
/// the wall and the blow. The engine multiplies in 64 bits, keeps the low 16 bits of the
/// quotient and only then raises 0 to the floor (0x00717740 returns a `short`).
pub fn building_damage(strength: u16, level: u8, raw: u16) -> u16 {
    let hit = u64::from(strength) * (u64::from(level) + 9) * u64::from(raw) / 1000;
    match (hit & 0xFFFF) as u16 {
        0 => BUILDING_DAMAGE_FLOOR,
        h => h,
    }
}

/// The building-damage multiplier of the attacker's unit (0x006D6D80, read off the attacker's
/// record +38 unit id): the orcs' and trolls' siege units 571 Zerstörer, 580/1286 Zermalmer
/// strike four times as hard, the 2239 Belagerungskämpfer ten times. Every other unit 1.
pub fn siege_multiplier(unit: u16) -> u16 {
    match unit {
        571 | 580 | 1286 => 4,
        2239 => 10,
        _ => 1,
    }
}

/// The building table, by engine index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Buildings {
    by_index: BTreeMap<u16, Building>,
}

/// Why a building chunk was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildingChunkError(pub String);

impl std::fmt::Display for BuildingChunkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "building chunk: {}", self.0)
    }
}

impl std::error::Error for BuildingChunkError {}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], BuildingChunkError> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len());
        let Some(end) = end else {
            return Err(BuildingChunkError(format!(
                "{n} bytes wanted at offset {}, {} left",
                self.at,
                self.bytes.len().saturating_sub(self.at)
            )));
        };
        let out = self.bytes.get(self.at..end).unwrap_or(&[]);
        self.at = end;
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, BuildingChunkError> {
        Ok(self.take(1)?.first().copied().unwrap_or(0))
    }

    fn u16(&mut self) -> Result<u16, BuildingChunkError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
        ]))
    }
}

impl Buildings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, index: u16, building: Building) {
        self.by_index.insert(index, building);
    }

    pub fn remove(&mut self, index: u16) -> Option<Building> {
        self.by_index.remove(&index)
    }

    pub fn get(&self, index: u16) -> Option<&Building> {
        self.by_index.get(&index)
    }

    /// The building at `index`, for a script action that changes its owner (SCRIPT-02-06).
    pub fn get_mut(&mut self, index: u16) -> Option<&mut Building> {
        self.by_index.get_mut(&index)
    }

    pub fn len(&self) -> usize {
        self.by_index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_index.is_empty()
    }

    /// The live buildings in index order.
    pub fn iter(&self) -> impl Iterator<Item = (u16, &Building)> {
        self.by_index
            .iter()
            .filter(|(_, b)| b.owner != NO_OWNER)
            .map(|(&i, b)| (i, b))
    }

    /// `BuildingInRangeCircle`: whether a live building of an accepted owner (and of `kind`, when
    /// `kind` is not 0) stands within `range` of `center` by [`engine_distance`].
    pub fn any_in_circle(&self, center: Cell, range: u16, owner: OwnerFilter, kind: u8) -> bool {
        self.iter().any(|(_, b)| {
            owner.accepts(b.owner)
                && (kind == 0 || b.kind == kind)
                && engine_distance(b.cell, center) <= range
        })
    }

    /// Read the buildings of a save's chunk `0x0A` version 11 (SAVE-01-13): `u16 max_used`,
    /// `u16 count`, then per building its index and record (position, owner, type, ..., a list
    /// of 7-byte entries, ...). Only position, owner and type are kept.
    pub fn from_save_chunk(payload: &[u8]) -> Result<Buildings, BuildingChunkError> {
        let mut c = Cursor {
            bytes: payload,
            at: 0,
        };
        let _max_used = c.u16()?;
        let count = c.u16()?;
        let mut out = Buildings::new();
        for _ in 0..count {
            let index = c.u16()?;
            let x = c.u16()?;
            let y = c.u16()?;
            let owner = c.u16()?;
            let kind = c.u8()?;
            // race, flags, eight words (build-up .. angle)
            c.take(2 + 16)?;
            let entries = usize::from(c.u16()?);
            c.take(entries * 7)?;
            // four words, worker count / max / level, entry point
            c.take(8 + 3 + 4)?;
            out.insert(
                index,
                Building {
                    cell: Cell::new(x, y),
                    owner,
                    kind,
                },
            );
        }
        if c.at != payload.len() {
            return Err(BuildingChunkError(format!(
                "{} bytes left after {count} buildings",
                payload.len() - c.at
            )));
        }
        Ok(out)
    }

    /// The buildings a map places (chunk `0x0B`, records of 9/10/11 bytes for versions 1/2/3:
    /// `u16 x, u16 y, u16 angle, ..., u8 type @8`), numbered from 1 in file order, owner 0 (what
    /// a new game's building table holds, SAVE-01-T3). The list and its level bytes come from
    /// [`map_buildings`], the one reader of the chunk.
    pub fn from_map(doc: &sf_map::MapDocument) -> Buildings {
        let mut out = Buildings::new();
        for (i, b) in map_buildings(doc).buildings.iter().enumerate() {
            let Ok(index) = u16::try_from(i + 1) else {
                break;
            };
            out.insert(
                index,
                Building {
                    cell: b.cell,
                    owner: 0,
                    kind: b.kind,
                },
            );
        }
        out
    }
}

/// One building the map's chunk `0x0B` places (the engine's reader `0x006DA6E0`): its cell, type,
/// angle and the **level** the add is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapBuilding {
    pub cell: Cell,
    pub kind: u8,
    /// The record's angle (`+4`, whole degrees).
    pub angle: u16,
    /// The level byte (`+9`) of a version-2/3 record; 1 on a version-1 record, which has none
    /// (0x006DA6E0 passes the constant 1 to the add).
    pub level: u8,
}

/// The map's building list and what its chunk left unread ([`map_buildings`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MapBuildings {
    pub buildings: Vec<MapBuilding>,
    /// Bytes after the last whole record. The engine opens the chunk, divides its remaining
    /// length by the record size and reads that many records (`remaining / stride`), so a short
    /// trailing run is **not** read: it places no building and is no default record. The map load
    /// does not fail for it (`ChunkFile_IsOK` covers the container, not this chunk's length).
    pub unread_tail: usize,
    /// The chunk version the reader opened: 3, 2 or 1; 0 when the map carries none of them (the
    /// engine's three probes then find no chunk and the load continues with no buildings) and
    /// `unknown_version` names the version it did find.
    pub version: u16,
    /// The record stride `version` selects (0 with no chunk of version 1..3).
    pub stride: usize,
    /// The version of a `0x0B` chunk the engine never opens (0 when the map has no such chunk).
    pub unknown_version: u16,
}

impl MapBuildings {
    /// The note a load should raise for this chunk, `None` when it read cleanly: an unknown
    /// version (a mod's own record layout, silently ignored by the engine) or a trailing partial
    /// record. A short chunk is not refused - the engine reads its whole records - but it is
    /// never turned into default buildings either.
    pub fn warning(&self) -> Option<String> {
        if self.stride == 0 {
            if self.unknown_version == 0 {
                return None;
            }
            return Some(format!(
                "map chunk 0x0B version {} is not 1, 2 or 3: the map's buildings are not \
                 placed (0x006DA6E0 tries version 3, then 2, then 1)",
                self.unknown_version
            ));
        }
        if self.unread_tail == 0 {
            return None;
        }
        Some(format!(
            "map chunk 0x0B v{}: {} byte(s) after the last whole {}-byte record are not a \
             record and are ignored (0x006DA6E0 reads remaining / stride records)",
            self.version, self.unread_tail, self.stride
        ))
    }
}

/// Read the map's buildings the way the engine's reader `0x006DA6E0` does: it opens chunk `0x0B`
/// version 3, else version 2, else version 1 (a chunk of any other version is never opened), and
/// reads `remaining / stride` whole records of 11/10/9 bytes. The version-1 record has no level
/// byte, so the add gets level 1; versions 2 and 3 carry it at `+9`. A trailing run shorter than
/// one record stays unread ([`MapBuildings::unread_tail`]).
///
/// One reader for the world's building table, the RTS records and the grid stamps: the three
/// readings could disagree (an unknown version fell back to a 9-byte stride in the record path),
/// and the record path filled a missing row with level 1 and angle 0.
pub fn map_buildings(doc: &sf_map::MapDocument) -> MapBuildings {
    let chunks = doc.chunks_with(0x0B);
    let found = [3u16, 2, 1]
        .into_iter()
        .find_map(|v| chunks.iter().find(|c| c.version == v).map(|c| (*c, v)));
    let Some((chunk, version)) = found else {
        return MapBuildings {
            unknown_version: chunks.first().map_or(0, |c| c.version),
            ..MapBuildings::default()
        };
    };
    let stride = match version {
        3 => 11,
        2 => 10,
        _ => 9,
    };
    let mut out = MapBuildings {
        buildings: Vec::new(),
        unread_tail: chunk.payload.len() % stride,
        version,
        stride,
        unknown_version: 0,
    };
    for r in chunk.payload.chunks_exact(stride) {
        let word = |at: usize| Some(u16::from_le_bytes([*r.get(at)?, *r.get(at + 1)?]));
        let (Some(x), Some(y), Some(angle), Some(&kind)) = (word(0), word(2), word(4), r.get(8))
        else {
            continue;
        };
        let level = if version >= 2 {
            r.get(9).copied().unwrap_or(1)
        } else {
            1
        };
        out.buildings.push(MapBuilding {
            cell: Cell::new(x, y),
            kind,
            angle,
            level,
        });
    }
    out
}

impl crate::world::World {
    /// How much of a building's current life is left, in percent 0..=100: the one number the
    /// damaged stages, the fire/smoke and the health bar read (COMBAT-01-14; the record's
    /// `@13 health_current` over `@15 life_current_max`). `None` when no building holds the index.
    pub fn building_health_percent(&self, building: u16) -> Option<u8> {
        let r = self.rts.records.get(&building)?;
        let max = r.life_current_max.max(1);
        Some((u32::from(r.health) * 100 / u32::from(max)) as u8)
    }

    /// Whether a building has fallen under attack (life 0; the record stays for the sink window
    /// and goes at the teardown, RTS-01-32). Worldfx draws the ruin while this is true.
    pub fn building_fallen(&self, building: u16) -> bool {
        self.rts
            .records
            .get(&building)
            .is_some_and(|r| r.health == 0)
    }

    /// The building standing on the footprint that covers `cell` (a right click's pick,
    /// INPUT-01-04): the first live record whose footprint holds the cell, in index order.
    /// A fallen building (health 0) is not picked.
    pub fn building_at(&self, cell: Cell) -> Option<u16> {
        for (index, r) in &self.rts.records {
            if r.health == 0 {
                continue;
            }
            // The anchor is stamped as the building's own bit beside the footprint (0x006D6A80
            // sets it after the mask); a click on it picks the building either way.
            let on = r.cell == cell
                || self
                    .building_cells(r.kind, r.angle)
                    .iter()
                    .filter_map(|(dx, dy, _)| cell_offset(r.cell, *dx, *dy))
                    .any(|inside| inside == cell);
            if on {
                return Some(*index);
            }
        }
        None
    }

    /// The solid cells of a building (the walls: Blocked on the grid), anchor included when the
    /// footprint is unknown. Empty for an unknown building.
    pub fn building_solid_cells(&self, building: u16) -> Vec<Cell> {
        let Some(r) = self.rts.records.get(&building) else {
            return Vec::new();
        };
        self.building_cells(r.kind, r.angle)
            .into_iter()
            .filter(|(_, _, bits)| *bits & crate::footprint::mask_bits::SOLID != 0)
            .filter_map(|(dx, dy, _)| cell_offset(r.cell, dx, dy))
            .collect()
    }

    /// A free standing cell beside a building's footprint for an attacker coming from `from`
    /// (the access cell the order writes into job 141's walk_to; ours: the free neighbour of
    /// the footprint nearest `from` by the engine's distance — the engine recomputed it per
    /// order, T-001 ticks 8567/8863 wrote different cells). `None`: no walkable neighbour.
    pub fn building_access(&self, building: u16, from: Cell) -> Option<Cell> {
        self.rts.records.get(&building)?;
        // The solid outline: the engine's entry cells are the ring just outside it
        // (0x006D7380, `Mask::building_entries`); the field margin around the walls is open
        // ground a figure stands on (melee44).
        let footprint = self.building_solid_cells(building);
        let mut best: Option<(u16, Cell)> = None;
        for edge in &footprint {
            for d in 0..8u8 {
                let Some(next) = edge.step(crate::direction::Direction::new(d)) else {
                    continue;
                };
                if footprint.contains(&next) {
                    continue;
                }
                let Some(state) = self.grid.cell(next) else {
                    continue;
                };
                let free = state.path_bits != 0
                    && state.flags & crate::map::cell_flags::BLOCKED == 0
                    && state.sector != 0;
                if !free {
                    continue;
                }
                let d = engine_distance(from, next);
                if best.is_none_or(|(bd, bc)| d < bd || (d == bd && next < bc)) {
                    best = Some((d, next));
                }
            }
        }
        best.map(|(_, cell)| cell)
    }
}

/// The cell at `anchor + (dx, dy)`, when it stays on the map.
fn cell_offset(anchor: Cell, dx: i32, dy: i32) -> Option<Cell> {
    let x = i32::from(anchor.x).checked_add(dx)?;
    let y = i32::from(anchor.y).checked_add(dy)?;
    let x = u16::try_from(x).ok()?;
    let y = u16::try_from(y).ok()?;
    Some(Cell::new(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_distance_is_long_plus_13_32_of_short() {
        let o = Cell::new(100, 100);
        assert_eq!(engine_distance(o, Cell::new(103, 100)), 3);
        assert_eq!(engine_distance(o, Cell::new(100, 97)), 3);
        // (3, 3): 3 + 39/32 = 4
        assert_eq!(engine_distance(o, Cell::new(103, 103)), 4);
        // (10, 2): 10 + 26/32 = 10
        assert_eq!(engine_distance(o, Cell::new(90, 102)), 10);
    }

    #[test]
    fn owner_and_kind_filter_the_circle() {
        let mut b = Buildings::new();
        b.insert(
            1,
            Building {
                cell: Cell::new(192, 166),
                owner: 0,
                kind: 7,
            },
        );
        let c = Cell::new(194, 164);
        assert!(b.any_in_circle(c, 3, OwnerFilter::Npc, 0));
        assert!(b.any_in_circle(c, 3, OwnerFilter::All, 7));
        assert!(!b.any_in_circle(c, 3, OwnerFilter::All, 8));
        assert!(!b.any_in_circle(c, 3, OwnerFilter::Player, 0));
        assert!(!b.any_in_circle(c, 1, OwnerFilter::Npc, 0));
        b.insert(
            1,
            Building {
                cell: Cell::new(192, 166),
                owner: NO_OWNER,
                kind: 7,
            },
        );
        assert!(!b.any_in_circle(c, 3, OwnerFilter::All, 0));
    }

    #[test]
    fn a_short_chunk_is_refused() {
        assert!(Buildings::from_save_chunk(&[1, 0, 1, 0, 1]).is_err());
        assert_eq!(
            Buildings::from_save_chunk(&[0, 0, 0, 0]),
            Ok(Buildings::new())
        );
    }

    #[test]
    fn the_building_blow_is_strength_times_level_times_raw_over_1000() {
        // 0x00717740: the hero (strength 25, level 1) rolling raw 4 chips 1 off a wall
        // (25 * 10 * 4 / 1000 = 1); a stronger attacker does proportionally more.
        assert_eq!(building_damage(25, 1, 4), 1);
        assert_eq!(building_damage(25, 1, 100), 25);
        assert_eq!(building_damage(100, 10, 9), 17);
        // The floor: even the weakest blow chips.
        assert_eq!(building_damage(1, 0, 1), 1);
        // The full range: no overflow, the low 16 bits kept, a wrapped 0 raised to the floor
        // (65535 * 264 * 65535 / 1000 = 0x4394_F9DB).
        assert_eq!(building_damage(u16::MAX, u8::MAX, u16::MAX), 0xF9DB);
        // 1000 * 10 * 6554 / 1000 = 65540 -> 4; 16 * 125 * 32768 / 1000 = 65536 -> 0 -> 1.
        assert_eq!(building_damage(1000, 1, 6554), 4);
        assert_eq!(building_damage(16, 116, 32768), 1);
    }

    #[test]
    fn the_siege_units_strike_four_and_ten_times_as_hard() {
        assert_eq!(siege_multiplier(571), 4);
        assert_eq!(siege_multiplier(580), 4);
        assert_eq!(siege_multiplier(1286), 4);
        assert_eq!(siege_multiplier(2239), 10);
        assert_eq!(siege_multiplier(137), 1);
        assert_eq!(siege_multiplier(0), 1);
    }

    /// The sim side of the damaged stages and the destruction the worldfx lane draws: one
    /// fraction, and the fallen flag of the sink window (COMBAT-01-14, RTS-01-32).
    #[test]
    fn the_health_fraction_and_the_fallen_flag_are_one_contract() {
        let mut w = crate::world::World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        let mut rec = crate::rts::construction::BuildingRecord {
            cell: Cell::new(5, 5),
            owner: 1,
            health: 30,
            life_current_max: 100,
            ..crate::rts::construction::BuildingRecord::default()
        };
        w.rts.records.insert(7, rec.clone());
        assert_eq!(w.building_health_percent(7), Some(30));
        assert!(!w.building_fallen(7));
        // A damaged stage reads the same number; the fall is life 0 with the record kept.
        rec.health = 0;
        w.rts.records.insert(7, rec);
        assert_eq!(w.building_health_percent(7), Some(0));
        assert!(w.building_fallen(7));
        assert_eq!(w.building_health_percent(8), None, "no such building");
        assert!(!w.building_fallen(8));
    }

    fn doc_with(chunks: Vec<sf_map::MapChunk>) -> sf_map::MapDocument {
        sf_map::MapDocument {
            chunks,
            ..sf_map::MapDocument::default()
        }
    }

    fn chunk(version: u16, payload: Vec<u8>) -> sf_map::MapChunk {
        sf_map::MapChunk {
            id: 0x0B,
            slot: 0,
            base_id: 0x0B,
            version,
            flags: 0,
            payload,
        }
    }

    fn record(x: u16, y: u16, angle: u16, kind: u8, level: u8) -> Vec<u8> {
        let mut r = Vec::new();
        r.extend_from_slice(&x.to_le_bytes());
        r.extend_from_slice(&y.to_le_bytes());
        r.extend_from_slice(&angle.to_le_bytes());
        r.extend_from_slice(&0u16.to_le_bytes());
        r.push(kind);
        r.push(level);
        r.push(0);
        r
    }

    /// SIM-23 (0x006DA6E0): the map's building list is read like the engine - whole records of
    /// the version's stride, the level byte of a v2/v3 record, level 1 on a v1 record - and a
    /// **short** chunk places its whole records and says so. It is not turned into a default
    /// level-1 building: the engine's reader divides the remaining length by the record size and
    /// ignores the tail; the map load does not fail for it.
    #[test]
    fn a_short_building_chunk_reads_whole_records_and_names_its_tail() {
        let mut payload = record(10, 20, 90, 4, 5);
        payload.extend_from_slice(&record(30, 40, 0, 7, 2));
        payload.extend_from_slice(&[0xAA; 4]);
        let doc = doc_with(vec![chunk(3, payload)]);
        let read = map_buildings(&doc);
        assert_eq!(read.stride, 11);
        assert_eq!(read.version, 3);
        assert_eq!(read.unread_tail, 4, "four bytes short of a third record");
        assert_eq!(
            read.buildings,
            vec![
                MapBuilding {
                    cell: Cell::new(10, 20),
                    kind: 4,
                    angle: 90,
                    level: 5
                },
                MapBuilding {
                    cell: Cell::new(30, 40),
                    kind: 7,
                    angle: 0,
                    level: 2
                },
            ],
            "two whole records; the tail is no building"
        );
        let warning = read.warning().unwrap_or_default();
        assert!(warning.contains("0x0B"), "{warning}");
        assert!(warning.contains('4'), "{warning}");
        assert_eq!(Buildings::from_map(&doc).len(), 2);

        // A v1 record has no level byte: the add gets 1 (0x006DA6E0's constant).
        let mut v1 = Vec::new();
        v1.extend_from_slice(&10u16.to_le_bytes());
        v1.extend_from_slice(&20u16.to_le_bytes());
        v1.extend_from_slice(&45u16.to_le_bytes());
        v1.extend_from_slice(&0u16.to_le_bytes());
        v1.push(9);
        let read = map_buildings(&doc_with(vec![chunk(1, v1)]));
        assert_eq!(read.stride, 9);
        assert_eq!(read.buildings.len(), 1);
        assert_eq!(
            read.buildings.first().map(|b| (b.angle, b.level)),
            Some((45, 1))
        );
        assert!(read.warning().is_none(), "a whole v1 chunk is clean");

        // The engine asks for version 3, then 2, then 1 whatever the file order: a v2 chunk after
        // a v1 one is the one read. A v2 record is 10 bytes (the level at `+9`).
        let mut v2 = record(3, 4, 0, 4, 6);
        v2.truncate(10);
        let read = map_buildings(&doc_with(vec![
            chunk(1, record(1, 2, 0, 4, 1)),
            chunk(2, v2),
        ]));
        assert_eq!(read.version, 2);
        assert_eq!(read.stride, 10);
        assert_eq!(read.unread_tail, 0);
        assert_eq!(
            read.buildings.first().map(|b| b.cell),
            Some(Cell::new(3, 4))
        );
        assert_eq!(read.buildings.first().map(|b| b.level), Some(6));

        // A version the engine never opens (tries 3, 2, 1) places nothing, and says so.
        let read = map_buildings(&doc_with(vec![chunk(4, record(1, 2, 0, 4, 1))]));
        assert_eq!(read.stride, 0);
        assert_eq!(read.unknown_version, 4);
        assert!(read.buildings.is_empty());
        assert!(read.warning().is_some_and(|w| w.contains("version 4")));
    }
}
