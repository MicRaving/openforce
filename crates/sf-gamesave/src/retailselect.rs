// SPDX-License-Identifier: GPL-3.0-or-later
//! What the player had selected, and the six control groups, in a save of the **original** game
//! (SAVE-01-T61).
//!
//! - chunk `0x1388` v2 (writer 0x00A296E0, reader 0x00A290E0): the selection, `u32 count`, then
//!   `{u32 kind, u32 id, u32 sort value}`.
//! - chunk `0x1389` v1, one per slot (writer 0x00A29790, reader 0x00A29200): `u32 count`, then
//!   `{u32 kind, u32 id}`. Slot 1 is the list of the figures an armed spell is cast by, which the
//!   original loses (its loader asks for slot 0, which no save has); slots 2..=7 are the control
//!   groups of the keys 1..=6.
//!
//! The kinds are those of the engine's entity references: 1 a figure, 2 a building, 3 a map
//! object.

use sf_game::figure::figure_flags;
use sf_game::World;
use sf_save::Dump;

/// The selection's chunk.
const CHUNK_SELECTION: u16 = 0x1388;
/// The chunk of the other lists, one per slot.
const CHUNK_LISTS: u16 = 0x1389;
/// The slot of the first control group.
const FIRST_GROUP_SLOT: u16 = 2;
/// How many control groups there are.
const GROUPS: u16 = 6;
/// The longest list the engine keeps (0x00A27DF0, 0x00A28E80).
const LONGEST_LIST: usize = 100;

const FIGURE: u32 = 1;
const BUILDING: u32 = 2;
const OBJECT: u32 = 3;

/// The sort value every selection entry carries in the retail saves (0x00A296E0).
const SORT_VALUE: u32 = 10;

/// What a save of the original had selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selected {
    /// Nothing, or only what is no longer there.
    Nothing,
    /// Figures, in the list's order.
    Figures(Vec<u16>),
    /// A building, by its record index.
    Building(u16),
    /// A map object (a monument, a bindstone, a portal), by its id.
    Object(u16),
}

/// The entries `{u32 kind, u32 id, ...}` of a list whose rows are `N` bytes long. The count is
/// only an upper bound: a cut list gives the rows it has.
fn entries<const N: usize>(payload: &[u8]) -> Vec<(u32, u16)> {
    let Some((count, rows)) = payload.split_first_chunk::<4>() else {
        return Vec::new();
    };
    let count = usize::try_from(u32::from_le_bytes(*count)).unwrap_or(usize::MAX);
    rows.as_chunks::<N>()
        .0
        .iter()
        .take(count.min(LONGEST_LIST))
        .filter_map(|row| {
            let (kind, rest) = row.split_first_chunk::<4>()?;
            let (id, _) = rest.split_first_chunk::<4>()?;
            let id = u16::try_from(u32::from_le_bytes(*id)).ok()?;
            Some((u32::from_le_bytes(*kind), id))
        })
        .collect()
}

/// Whether the entity is still there: the engine's pass over its lists (0x00A294E0, 0x00A2A010)
/// drops a figure that is free, only reserved or dead, and a building or object that is gone.
fn stands(world: &World, (kind, id): (u32, u16)) -> bool {
    match kind {
        FIGURE => world.figure(id).is_some_and(|f| {
            !f.is_free()
                && !f.has_flag(figure_flags::RESERVED_ONLY)
                && !f.has_flag(figure_flags::DEAD)
        }),
        BUILDING => world.rts.records.contains_key(&id),
        OBJECT => world.map_objects.object(id).is_some() || world.rts.monuments.contains_key(&id),
        _ => false,
    }
}

/// The owner of an entity (0x0086EC60); a map object has one only as a monument.
fn owner(world: &World, (kind, id): (u32, u16)) -> Option<u16> {
    match kind {
        FIGURE => world.figure(id).map(|f| f.owner),
        BUILDING => world.rts.records.get(&id).map(|b| b.owner),
        OBJECT => world.rts.monuments.get(&id).map(|m| m.owner),
        _ => None,
    }
}

fn figures(list: &[(u32, u16)]) -> Vec<u16> {
    let mut out = Vec::new();
    for (kind, id) in list {
        if *kind == FIGURE && !out.contains(id) {
            out.push(*id);
        }
    }
    out
}

/// The selection of a dump, for the player `player`; `None` when the dump has no such chunk.
///
/// After reading, the engine takes what is not the player's out of a selection of **more than
/// one** entry (0x00A29640): a single foreign figure or a free monument may well be selected.
pub(crate) fn selection(dump: &Dump, world: &World, player: u16) -> Option<Selected> {
    let chunk = dump.chunk(CHUNK_SELECTION, 0).filter(|c| c.version == 2)?;
    let mut list = entries::<12>(&chunk.payload);
    if list.len() > 1 {
        list.retain(|e| owner(world, *e) == Some(player));
    }
    list.retain(|e| stands(world, *e));
    let figures = figures(&list);
    if !figures.is_empty() {
        return Some(Selected::Figures(figures));
    }
    Some(match list.first() {
        Some((BUILDING, id)) => Selected::Building(*id),
        Some((OBJECT, id)) => Selected::Object(*id),
        _ => Selected::Nothing,
    })
}

/// The control groups of a dump, always six lists. The engine keeps only the player's own entries
/// (0x00A2A140); this build's groups hold figures, as the original's do in play (its group key
/// stores the selection of the player's own figures, INPUT-01-13).
pub(crate) fn groups(dump: &Dump, world: &World, player: u16) -> Vec<Vec<u16>> {
    (FIRST_GROUP_SLOT..FIRST_GROUP_SLOT + GROUPS)
        .map(|slot| {
            let mut list = dump
                .chunk(CHUNK_LISTS, slot)
                .filter(|c| c.version == 1)
                .map(|c| entries::<8>(&c.payload))
                .unwrap_or_default();
            list.retain(|e| owner(world, *e) == Some(player) && stands(world, *e));
            figures(&list)
        })
        .collect()
}

/// The `0x1388` v2 payload of a selection: `u32 count`, then per entry `{u32 kind, u32 id,
/// u32 sort value}` (sort value 10), at most 100 entries (0x00A296E0).
pub fn selection_payload(selected: &Selected) -> Vec<u8> {
    let rows: Vec<(u32, u16)> = match selected {
        Selected::Figures(slots) => slots
            .iter()
            .take(LONGEST_LIST)
            .map(|id| (FIGURE, *id))
            .collect(),
        Selected::Building(id) => vec![(BUILDING, *id)],
        Selected::Object(id) => vec![(OBJECT, *id)],
        Selected::Nothing => Vec::new(),
    };
    let mut out = Vec::with_capacity(4 + rows.len() * 12);
    out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    for (kind, id) in rows {
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&u32::from(id).to_le_bytes());
        out.extend_from_slice(&SORT_VALUE.to_le_bytes());
    }
    out
}

/// The `0x1389` v1 payload of one list (a control group): `u32 count`, then per figure `{u32
/// kind = 1, u32 id}`, at most 100 entries (0x00A29790).
pub fn list_payload(figures: &[u16]) -> Vec<u8> {
    let n = figures.len().min(LONGEST_LIST);
    let mut out = Vec::with_capacity(4 + n * 8);
    out.extend_from_slice(&(n as u32).to_le_bytes());
    for id in figures.iter().take(n) {
        out.extend_from_slice(&FIGURE.to_le_bytes());
        out.extend_from_slice(&u32::from(*id).to_le_bytes());
    }
    out
}

/// The player's selection and six control groups as the engine's own chunks carry them
/// (SAVE-01-T61): what a save writes into dump chunk `0x1388` v2 slot 0 and `0x1389` v1 slots
/// 1..=7 (slot 1 the empty casters list, slots 2..=7 the groups of keys 1..=6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiChunks {
    pub selection: Selected,
    /// Six lists in key order 1..=6; a missing list is empty.
    pub groups: Vec<Vec<u16>>,
}

impl Default for UiChunks {
    fn default() -> Self {
        Self {
            selection: Selected::Nothing,
            groups: Vec::new(),
        }
    }
}

impl UiChunks {
    /// The `(base id, slot, version, payload)` chunks of these lists in write order.
    pub fn chunks(&self) -> Vec<(u16, u16, u16, Vec<u8>)> {
        let mut out = vec![(CHUNK_SELECTION, 0, 2, selection_payload(&self.selection))];
        out.push((CHUNK_LISTS, 1, 1, list_payload(&[])));
        for n in 0..GROUPS {
            let list = self
                .groups
                .get(usize::from(n))
                .map_or(&[][..], Vec::as_slice);
            out.push((CHUNK_LISTS, FIRST_GROUP_SLOT + n, 1, list_payload(list)));
        }
        out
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
    use sf_game::rts::{BuildingRecord, Monument, SpecialObject};
    use sf_game::{Cell, Figure, JobTable, MapGrid};
    use sf_save::SaveChunk;

    fn world() -> World {
        let mut w = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        for i in 1..=8u16 {
            let cell = Cell::new(i, 2);
            let owner = if i == 5 || i == 8 { 2 } else { 1 };
            w.insert(
                i,
                Figure {
                    owner,
                    cell,
                    destination: cell,
                    ..Figure::default()
                },
            );
        }
        w.figure_mut(6).unwrap().flags |= figure_flags::DEAD;
        w.figure_mut(7).unwrap().flags |= figure_flags::RESERVED_ONLY;
        w.rts.records.insert(
            3,
            BuildingRecord {
                owner: 1,
                ..BuildingRecord::default()
            },
        );
        w.rts.records.insert(
            4,
            BuildingRecord {
                owner: 2,
                ..BuildingRecord::default()
            },
        );
        w.rts.monuments.insert(
            9,
            Monument::placed_with(
                &SpecialObject {
                    id: 9,
                    kind: 0x301,
                    cell: Cell::new(5, 5),
                    angle: 0,
                    capacity: 1,
                },
                0,
            ),
        );
        w
    }

    fn dump_of(chunks: Vec<(u16, u16, u16, Vec<u8>)>) -> Dump {
        Dump {
            outer_index: 0,
            file_name: "test.sav".into(),
            chunks: chunks
                .into_iter()
                .map(|(base, slot, version, payload)| SaveChunk {
                    id: (u32::from(slot) << 16) | u32::from(base),
                    slot,
                    base_id: base,
                    flags: 0,
                    data_size: payload.len() as u32,
                    version,
                    decompressed_size: 0,
                    payload_offset: 0,
                    payload,
                })
                .collect(),
        }
    }

    /// Chunk 0x1388's rows: `{u32 kind, u32 id, u32 sort value}` after the count.
    fn picked(count: u32, rows: &[(u32, u16)]) -> Vec<u8> {
        let mut out = count.to_le_bytes().to_vec();
        for (kind, id) in rows {
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&u32::from(*id).to_le_bytes());
            out.extend_from_slice(&10u32.to_le_bytes());
        }
        out
    }

    /// Chunk 0x1389's rows: `{u32 kind, u32 id}` after the count.
    fn grouped(count: u32, rows: &[(u32, u16)]) -> Vec<u8> {
        let mut out = count.to_le_bytes().to_vec();
        for (kind, id) in rows {
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&u32::from(*id).to_le_bytes());
        }
        out
    }

    fn selection_of(rows: &[(u32, u16)]) -> Option<Selected> {
        let w = world();
        let dump = dump_of(vec![(
            CHUNK_SELECTION,
            0,
            2,
            picked(rows.len() as u32, rows),
        )]);
        selection(&dump, &w, 1)
    }

    #[test]
    fn a_selection_of_more_than_one_keeps_the_players_entries() {
        // Two own figures: both kept, in the list's order.
        assert_eq!(
            selection_of(&[(FIGURE, 2), (FIGURE, 1)]),
            Some(Selected::Figures(vec![2, 1]))
        );
        // Another owner's figure in a list of several leaves; a single one stays selected.
        assert_eq!(
            selection_of(&[(FIGURE, 1), (FIGURE, 5), (FIGURE, 2)]),
            Some(Selected::Figures(vec![1, 2]))
        );
        assert_eq!(
            selection_of(&[(FIGURE, 5)]),
            Some(Selected::Figures(vec![5]))
        );
        // An own building and an own figure: the figures are the selection.
        assert_eq!(
            selection_of(&[(BUILDING, 3), (FIGURE, 1)]),
            Some(Selected::Figures(vec![1]))
        );
        // Two entries and none the player's: nothing.
        assert_eq!(
            selection_of(&[(BUILDING, 4), (FIGURE, 5)]),
            Some(Selected::Nothing)
        );
    }

    #[test]
    fn dead_reserved_or_gone_entries_are_left_out() {
        assert_eq!(selection_of(&[(FIGURE, 6)]), Some(Selected::Nothing));
        assert_eq!(selection_of(&[(FIGURE, 7)]), Some(Selected::Nothing));
        assert_eq!(selection_of(&[(FIGURE, 40)]), Some(Selected::Nothing));
        assert_eq!(selection_of(&[(BUILDING, 12)]), Some(Selected::Nothing));
        assert_eq!(selection_of(&[(OBJECT, 99)]), Some(Selected::Nothing));
        assert_eq!(
            selection_of(&[(FIGURE, 1), (FIGURE, 6), (FIGURE, 40)]),
            Some(Selected::Figures(vec![1]))
        );
        assert_eq!(selection_of(&[]), Some(Selected::Nothing));
    }

    #[test]
    fn a_single_building_or_object_is_selected() {
        // A foreign building as the only entry is a selection, not filtered (0x00A29640 runs
        // only above one entry).
        assert_eq!(selection_of(&[(BUILDING, 4)]), Some(Selected::Building(4)));
        assert_eq!(selection_of(&[(BUILDING, 3)]), Some(Selected::Building(3)));
        assert_eq!(selection_of(&[(OBJECT, 9)]), Some(Selected::Object(9)));
        // An unknown kind is nothing.
        assert_eq!(selection_of(&[(9, 1)]), Some(Selected::Nothing));
    }

    #[test]
    fn a_cut_or_foreign_selection_chunk_reads_what_it_has() {
        let w = world();
        // Count larger than the rows: the rows that are complete count.
        let cut = dump_of(vec![(CHUNK_SELECTION, 0, 2, picked(3, &[(FIGURE, 1)]))]);
        assert_eq!(selection(&cut, &w, 1), Some(Selected::Figures(vec![1])));
        // A row short of its twelve bytes is left out, no panic.
        let mut short = picked(2, &[(FIGURE, 1)]);
        short.extend_from_slice(&[1, 0, 0, 0, 2, 0]);
        let dump = dump_of(vec![(CHUNK_SELECTION, 0, 2, short)]);
        assert_eq!(selection(&dump, &w, 1), Some(Selected::Figures(vec![1])));
        // A count that would be huge stops at the engine's list limit and the bytes it has.
        let huge = dump_of(vec![(
            CHUNK_SELECTION,
            0,
            2,
            picked(u32::MAX, &[(FIGURE, 2)]),
        )]);
        assert_eq!(selection(&huge, &w, 1), Some(Selected::Figures(vec![2])));
        // Two bytes only: no chunk is read.
        let tiny = dump_of(vec![(CHUNK_SELECTION, 0, 2, vec![1, 0])]);
        assert_eq!(selection(&tiny, &w, 1), Some(Selected::Nothing));
        // Another version, or no chunk: not read.
        let old = dump_of(vec![(CHUNK_SELECTION, 0, 1, picked(1, &[(FIGURE, 1)]))]);
        assert_eq!(selection(&old, &w, 1), None);
        assert_eq!(selection(&dump_of(vec![]), &w, 1), None);
    }

    #[test]
    fn the_groups_are_slots_two_to_seven_of_the_players_live_figures() {
        let w = world();
        let dump = dump_of(vec![
            // Slot 1 is the figures an armed spell is cast by, not a group.
            (CHUNK_LISTS, 1, 1, grouped(1, &[(FIGURE, 6)])),
            (
                CHUNK_LISTS,
                2,
                1,
                grouped(
                    6,
                    &[
                        (FIGURE, 1),
                        (FIGURE, 2),
                        (FIGURE, 5),
                        (FIGURE, 6),
                        (FIGURE, 7),
                        (FIGURE, 1),
                    ],
                ),
            ),
            // A player's building is not a figure of this build's group.
            (CHUNK_LISTS, 4, 1, grouped(1, &[(BUILDING, 3)])),
            (CHUNK_LISTS, 5, 2, grouped(1, &[(FIGURE, 1)])),
            (CHUNK_LISTS, 7, 1, grouped(1, &[(FIGURE, 2)])),
            (CHUNK_LISTS, 8, 1, grouped(1, &[(FIGURE, 1)])),
        ]);
        let lists = groups(&dump, &w, 1);
        assert_eq!(lists.len(), 6);
        assert_eq!(lists[0], vec![1, 2]);
        assert_eq!(lists[1], Vec::<u16>::new());
        assert_eq!(lists[2], Vec::<u16>::new());
        assert_eq!(lists[3], Vec::<u16>::new());
        assert_eq!(lists[4], Vec::<u16>::new());
        assert_eq!(lists[5], vec![2]);
    }

    #[test]
    fn a_cut_group_chunk_reads_what_it_has_and_none_is_six_empty_lists() {
        let w = world();
        let dump = dump_of(vec![
            (CHUNK_LISTS, 2, 1, grouped(u32::MAX, &[(FIGURE, 1)])),
            (CHUNK_LISTS, 3, 1, vec![2, 0]),
            (CHUNK_LISTS, 4, 1, vec![]),
        ]);
        let lists = groups(&dump, &w, 1);
        assert_eq!(lists[0], vec![1]);
        assert_eq!(lists[1], Vec::<u16>::new());
        assert_eq!(lists[2], Vec::<u16>::new());
        assert_eq!(groups(&dump_of(vec![]), &w, 1), vec![Vec::<u16>::new(); 6]);
    }

    /// SAVE-01-T61: the payloads the save writes are the ones the decoder reads: selection
    /// entries with the sort value 10, six groups in slots 2..=7, slot 1 the empty casters list.
    #[test]
    fn the_written_selection_and_groups_read_back() {
        let w = world();
        let sel = Selected::Figures(vec![1, 2, 3]);
        assert_eq!(
            selection_payload(&Selected::Building(3)),
            vec![1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 10, 0, 0, 0],
            "one building entry with sort value 10"
        );
        assert_eq!(
            list_payload(&[1, 3]),
            vec![2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0]
        );
        let d = dump_of(vec![(0x1388, 0, 2, selection_payload(&sel))]);
        assert_eq!(selection(&d, &w, 1), Some(Selected::Figures(vec![1, 2, 3])));
        let d = dump_of(vec![(0x1388, 0, 2, selection_payload(&Selected::Nothing))]);
        assert_eq!(selection(&d, &w, 1), Some(Selected::Nothing));
        let ui = UiChunks {
            selection: Selected::Figures(vec![1, 2]),
            groups: vec![vec![1, 3], vec![2], vec![1, 2, 3]],
        };
        let chunks = ui.chunks();
        assert_eq!(chunks.len(), 8, "selection, casters list and six groups");
        assert_eq!(
            chunks[1],
            (0x1389, 1, 1, vec![0, 0, 0, 0]),
            "slot 1 is the empty casters list"
        );
        let d = dump_of(chunks);
        assert_eq!(selection(&d, &w, 1), Some(Selected::Figures(vec![1, 2])));
        assert_eq!(
            groups(&d, &w, 1),
            vec![
                vec![1, 3],
                vec![2],
                vec![1, 2, 3],
                Vec::new(),
                Vec::new(),
                Vec::new()
            ]
        );
    }
}
