// SPDX-License-Identifier: GPL-3.0-or-later
//! The action slots of a figure record (SPELL-01-07, SPELL-01-50): the fifteen entries at save
//! layout `+182` (runtime `+0xB8`), 12 bytes each:
//! `{u16 type, u16 id, u32 recast_self_until, u32 recast_other_until}`.
//!
//! - The type says what the action is: a spell action has a type in `1..=9999` (the spell's line)
//!   and the spell's id in the second word (0x00679F40; the tower's reach read 0x006E29A0 takes
//!   the second word as the spell row's id); `0` is a worker's build action (its second word the
//!   plan), `10000`/`10001` the blow and second-hand blow (0x00679E30) and `10002` the shot
//!   (0x006FEB70).
//! - The engine fills the slots at a figure's creation from its unit's spells, levelled
//!   (0x00700C45 -> 0x006F7C2B) and from its weapons (0x006FF9F5); `AddAction` 0x006AE0B0 puts an
//!   entry into the first empty slot (`0xFFFF`, the list cleared to `0xFF` by 0x006AE730), and
//!   `SetAction` 0x006B6610 overwrites one. It is the figure's memorised bar: the battle check
//!   0x0075C5C1 walks the slots, the action bar reads them (0x006B19C0).
//! - A cast (job 7, 0x006E7170) stamps the slots through 0x006B6DF0: every spell slot whose
//!   `{type, id}` is the cast spell gets `self_until = now + RecastTime` and
//!   `other_until = now + 20`; every other spell slot copies the `other_until` alone.
//!
//! This module reads the slots of a figure record image and adopts them for a unit figure as its
//! spell bar and recast stamps (SAVE-01-T62); the record keeps its bytes as carried
//! (`docs/spec/SAVE-01.md` SAVE-01-62), so no other code has to write them for a save.

use std::collections::BTreeMap;

use super::RecastStamps;
use crate::figure::Figure;
use crate::world::World;

/// How many action slots a figure record has.
pub const SLOTS: usize = 15;
/// Where the slots start in the 691-byte save record (`+182`, runtime `+0xB8`).
const ACTIONS_AT: usize = 182;
/// One slot's size: `{u16 type, u16 id, u32 self, u32 other}`.
const ACTION_SIZE: usize = 12;
/// The type of an empty slot (the list is cleared to `0xFF`, 0x006AE730).
pub const EMPTY: u16 = 0xFFFF;
/// The last type 0x00679F40 calls a spell action (every type from 1 up to this is a spell).
pub const LAST_SPELL_TYPE: u16 = 9999;

/// One action slot of a figure record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FigureAction {
    /// The action's type: the spell's line for a spell (1..=9999), 0 for a build action, 10000
    /// and up for the weapon actions.
    pub kind: u16,
    /// The spell id for a spell action (the record's second word).
    pub id: u16,
    /// The tick the action's own recast runs out at (`0` when never cast).
    pub self_until: u32,
    /// The tick the shared recast copied onto the spell slots runs out at.
    pub other_until: u32,
}

impl Default for FigureAction {
    fn default() -> Self {
        Self::empty()
    }
}

impl FigureAction {
    /// An empty slot as the engine clears the list: every byte `0xFF` (0x006AE730); the same is
    /// what a record image too short for this slot reads as.
    pub const fn empty() -> Self {
        FigureAction {
            kind: EMPTY,
            id: EMPTY,
            self_until: u32::MAX,
            other_until: u32::MAX,
        }
    }

    /// Whether this slot is a spell action: the type is not zero and below 10000 (0x00679F40).
    pub fn is_spell(&self) -> bool {
        self.kind != 0 && self.kind <= LAST_SPELL_TYPE
    }
}

/// One 12-byte slot; `None` when the bytes are shorter than a slot.
fn slot_of(row: &[u8]) -> Option<FigureAction> {
    let (kind, rest) = row.split_first_chunk::<2>()?;
    let (id, rest) = rest.split_first_chunk::<2>()?;
    let (own, rest) = rest.split_first_chunk::<4>()?;
    let other = rest.get(..4).and_then(|b| <[u8; 4]>::try_from(b).ok())?;
    Some(FigureAction {
        kind: u16::from_le_bytes(*kind),
        id: u16::from_le_bytes(*id),
        self_until: u32::from_le_bytes(*own),
        other_until: u32::from_le_bytes(other),
    })
}

/// The fifteen action slots of a figure record image (691 bytes, save layout `+182`). A shorter
/// image gives empty slots, never a panic.
pub fn actions_of(image: &[u8]) -> [FigureAction; SLOTS] {
    std::array::from_fn(|k| {
        let at = ACTIONS_AT + ACTION_SIZE * k;
        image
            .get(at..at + ACTION_SIZE)
            .and_then(slot_of)
            .unwrap_or_else(FigureAction::empty)
    })
}

/// Write `actions` into a 691-byte figure record image at save layout `+182`. `false` when the
/// image is too short (nothing written).
pub fn write_actions(image: &mut [u8], actions: &[FigureAction; SLOTS]) -> bool {
    let Some(span) = image.get_mut(ACTIONS_AT..ACTIONS_AT + ACTION_SIZE * SLOTS) else {
        return false;
    };
    for (row, action) in span
        .as_chunks_mut::<ACTION_SIZE>()
        .0
        .iter_mut()
        .zip(actions)
    {
        row[0..2].copy_from_slice(&action.kind.to_le_bytes());
        row[2..4].copy_from_slice(&action.id.to_le_bytes());
        row[4..8].copy_from_slice(&action.self_until.to_le_bytes());
        row[8..12].copy_from_slice(&action.other_until.to_le_bytes());
    }
    true
}

/// The action slots the engine gives a figure at creation from its weapons (0x006FF9F5): the
/// plain blow (type 10000) first when the figure can strike or is the avatar, then the second
/// one-handed blow (10001) and the shot (10002); every other slot is empty (`0xFF`). This is the
/// creation list `SAVE-01-T6` writes for a fresh save and the world materialises before its own
/// records carry a bar.
pub fn weapon_actions(figure: &Figure, is_avatar: bool) -> [FigureAction; SLOTS] {
    const BLOW: FigureAction = FigureAction {
        kind: 10000,
        id: 1,
        self_until: 0,
        other_until: 0,
    };
    const DUAL: FigureAction = FigureAction {
        kind: 10001,
        id: 1,
        self_until: 0,
        other_until: 0,
    };
    const SHOT: FigureAction = FigureAction {
        kind: 10002,
        id: 1,
        self_until: 0,
        other_until: 0,
    };
    let strikes = figure.melee.max_damage > 0 || figure.ranged.max_damage > 0;
    let mut out = [FigureAction::empty(); SLOTS];
    let mut at = 0usize;
    if is_avatar || strikes {
        if let Some(cell) = out.get_mut(at) {
            *cell = BLOW;
            at += 1;
        }
    }
    for (wanted, entry) in [(figure.dual_wields, DUAL), (figure.shoots, SHOT)] {
        if wanted && at < SLOTS {
            if let Some(cell) = out.get_mut(at) {
                *cell = entry;
            }
            at += 1;
        }
    }
    out
}

/// The action list after a unit's spell bar and recast stamps are put into it, the engine's
/// equipment refresh (0x006FF9F5 clears the list and puts the weapon and build actions; 0x00700C45
/// appends the unit's spell actions and re-points their levels): the non-spell entries (weapons,
/// build actions) stay in order at the front, then one spell action per spell of `book` in bar
/// order, then empty slots. A spell action keeps the type (`kind`, its line) an existing slot of
/// the same spell had, else takes the spell row's line (`line_of`); a spell whose line cannot be
/// told is left out. `recasts` gives each spell slot its own stamp and the shared stamp.
pub fn with_unit_spells(
    existing: &[FigureAction; SLOTS],
    book: &[u16],
    recasts: Option<&RecastStamps>,
    line_of: &dyn Fn(u16) -> Option<u16>,
) -> [FigureAction; SLOTS] {
    let own = |spell: u16| -> u32 {
        recasts
            .and_then(|s| s.spells.get(&spell))
            .copied()
            .map_or(0, |until| u32::try_from(until).unwrap_or(u32::MAX))
    };
    let shared = recasts.map_or(0, |s| u32::try_from(s.global).unwrap_or(u32::MAX));
    let mut out = [FigureAction::empty(); SLOTS];
    let mut at = 0usize;
    for action in existing {
        if action.kind != EMPTY && !action.is_spell() && at < SLOTS {
            if let Some(cell) = out.get_mut(at) {
                *cell = *action;
            }
            at += 1;
        }
    }
    for &spell in book {
        if at >= SLOTS {
            break;
        }
        let kind = existing
            .iter()
            .find(|a| a.is_spell() && a.id == spell && a.kind != 0)
            .map(|a| a.kind)
            .or_else(|| line_of(spell));
        let Some(kind) = kind.filter(|k| *k != 0 && *k <= LAST_SPELL_TYPE) else {
            continue;
        };
        if let Some(cell) = out.get_mut(at) {
            *cell = FigureAction {
                kind,
                id: spell,
                self_until: own(spell),
                other_until: shared,
            };
        }
        at += 1;
    }
    out
}

/// Write a unit figure's spell bar and recast stamps from the world into a record image's action
/// slots when the image does not already hold them (`with_unit_spells`): the save-time sync, and
/// the fresh builder's. `false` and untouched image when the figure is no unit figure or the image
/// already matches (an unchanged resave stays byte for byte).
pub fn write_unit_bar(world: &World, figure: &Figure, handle: u16, image: &mut [u8]) -> bool {
    if !holds_unit_actions(figure) || world.handlers.spells.is_empty() {
        // Without GameData there is no spell catalogue to tell a bar's lines from an unknown
        // image's: the record keeps its own slots (SAVE-01 identity for a raw load/resave).
        return false;
    }
    let existing = actions_of(image);
    let (img_book, img_recasts) = book_and_recasts(&existing);
    let canonical = |r: &RecastStamps| (!r.spells.is_empty() || r.global != 0).then(|| r.clone());
    let want = world.handlers.recasts.get(&handle).and_then(canonical);
    let have = canonical(&img_recasts);
    if img_book.as_slice() == world.spellbook(handle) && want == have {
        return false;
    }
    let slots = with_unit_spells(
        &existing,
        world.spellbook(handle),
        want.as_ref(),
        &|spell| world.handlers.spells.row(spell).map(|r| r.line),
    );
    if slots == existing {
        return false;
    }
    write_actions(image, &slots)
}

/// What the action slots say for a figure: its spell bar (the spell ids of the spell actions in
/// slot order; a slot holding spell 0 casts nothing and is left out) and the recast stamps (the
/// own stamp of each spell with a non-zero one, and the highest shared stamp). A figure with no
/// spell action gets an empty bar and no stamps.
pub fn book_and_recasts(actions: &[FigureAction; SLOTS]) -> (Vec<u16>, RecastStamps) {
    let mut book = Vec::new();
    let mut recasts = RecastStamps::default();
    for action in actions.iter().filter(|a| a.is_spell()) {
        if action.id == 0 {
            continue;
        }
        book.push(action.id);
        if action.self_until != 0 {
            let until = u64::from(action.self_until);
            recasts
                .spells
                .entry(action.id)
                .and_modify(|had| *had = (*had).max(until))
                .or_insert(until);
        }
        recasts.global = recasts.global.max(u64::from(action.other_until));
    }
    (book, recasts)
}

/// Whether a figure's spells are its action slots' (a unit figure): every figure with a unit
/// row except a hero and the avatar, whose spells are their character's
/// ([`super::has_unit_spells`]).
pub fn holds_unit_actions(f: &Figure) -> bool {
    super::has_unit_spells(f)
}

impl World {
    /// The action slots of `figure` after the unit's bar and recast stamps are written into the
    /// list (`with_unit_spells`). Read-only; `None` for a free or missing figure.
    fn unit_slots_now(&self, figure: u16) -> Option<([FigureAction; SLOTS], bool)> {
        let f = self.figure(figure)?;
        if f.is_free() {
            return None;
        }
        let unit = holds_unit_actions(f);
        let mut slots = f.actions;
        if unit {
            let recasts = self.handlers.recasts.get(&figure);
            slots = with_unit_spells(&slots, self.spellbook(figure), recasts, &|spell| {
                self.handlers.spells.row(spell).map(|r| r.line)
            });
        }
        Some((slots, unit))
    }

    /// Write the world's spell bar and recast stamps of a unit figure into its action slots
    /// (0x00700C45 / 0x006B6DF0): a cast stamps the slots, a learned spell gets its slot at the
    /// next save. Does nothing to a figure that is free or not a unit figure.
    pub fn refresh_unit_actions(&mut self, figure: u16) {
        let Some((slots, unit)) = self.unit_slots_now(figure) else {
            return;
        };
        if unit {
            if let Some(f) = self.figure_mut(figure) {
                f.actions = slots;
            }
        }
    }

    /// The slots an `AddAction` of `{kind, id}` would leave (0x006AE0B0's first empty slot): the
    /// unit's bar is materialised into the list first, then the action takes the first slot whose
    /// type is `0xFFFF`. `None` when the figure is free or missing or all fifteen slots are full.
    pub fn preview_add_action(
        &self,
        figure: u16,
        kind: u16,
        id: u16,
    ) -> Option<[FigureAction; SLOTS]> {
        let (mut slots, _) = self.unit_slots_now(figure)?;
        let first = slots.iter_mut().find(|a| a.kind == EMPTY)?;
        *first = FigureAction {
            kind,
            id,
            self_until: 0,
            other_until: 0,
        };
        Some(slots)
    }

    /// Put final action slots into a figure (an `AddAction` applied): a unit figure's spell bar is
    /// rebuilt from the spell actions in slot order and its recast stamps stay what the world has
    /// (the engine's AddAction writes no stamp); a free or missing figure is ignored.
    pub fn set_figure_actions(&mut self, figure: u16, slots: &[FigureAction; SLOTS]) {
        let Some(f) = self.figure(figure) else {
            return;
        };
        if f.is_free() {
            return;
        }
        let unit = holds_unit_actions(f);
        if let Some(f) = self.figure_mut(figure) {
            f.actions = *slots;
        }
        if unit {
            let (book, _) = book_and_recasts(slots);
            if book.is_empty() {
                self.handlers.spellbooks.remove(&figure);
            } else {
                self.handlers.spellbooks.insert(figure, book);
            }
        }
    }

    /// The engine's `AddAction` (0x006AE0B0; SPELL-01-50): materialise the figure's bar into its
    /// action list, put `{kind, id}` into the first empty slot (type `0xFFFF`) of the fifteen, and
    /// for a unit figure rebuild its spell bar from the spell actions (recasts unchanged).
    /// `false` when the figure is missing or the list is full.
    pub fn add_figure_action(&mut self, figure: u16, kind: u16, id: u16) -> bool {
        let Some(slots) = self.preview_add_action(figure, kind, id) else {
            return false;
        };
        self.set_figure_actions(figure, &slots);
        true
    }

    /// The engine's `GetAction` slot copy (0x006B19C0): slot `slot` (`0..15`) of `figure`'s action
    /// list. `None` for a missing or free figure or a slot past the fifteen.
    pub fn figure_action(&self, figure: u16, slot: u16) -> Option<FigureAction> {
        let f = self.figure(figure)?;
        if f.is_free() {
            return None;
        }
        f.actions.get(usize::from(slot)).copied()
    }

    /// Give `figure` the spells and recast stamps its action slots hold (SPELL-01-07): the bar a
    /// unit figure was created with and the stamps a cast put on it. A hero or the avatar does not
    /// take them (their spells are their character's); `false` for it and for a free slot. The
    /// bar replaces any the figure had, so an empty list of spell actions is an empty bar.
    pub fn adopt_action_slots(&mut self, figure: u16, actions: &[FigureAction; SLOTS]) -> bool {
        let Some(f) = self.figure(figure) else {
            return false;
        };
        if !holds_unit_actions(f) {
            return false;
        }
        let (book, recasts) = book_and_recasts(actions);
        if book.is_empty() {
            self.handlers.spellbooks.remove(&figure);
        } else {
            self.handlers.spellbooks.insert(figure, book);
        }
        if recasts.spells.is_empty() && recasts.global == 0 {
            self.handlers.recasts.remove(&figure);
        } else {
            self.handlers.recasts.insert(figure, recasts);
        }
        if let Some(f) = self.figure_mut(figure) {
            f.actions = *actions;
        }
        true
    }
}

/// The recast map the action slots of a save spell out: one entry for each figure whose slots carry
/// a non-zero stamp. This is the map [`World::adopt_action_slots`] puts into the world from the
/// same slots (a world that has not cast since holds exactly it, SAVE-01-T60).
pub fn recasts_from_actions(
    actions: &BTreeMap<u16, [FigureAction; SLOTS]>,
) -> BTreeMap<u16, RecastStamps> {
    actions
        .iter()
        .filter_map(|(figure, slots)| {
            let (_, recasts) = book_and_recasts(slots);
            (!recasts.spells.is_empty() || recasts.global != 0).then_some((*figure, recasts))
        })
        .collect()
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
    use crate::figure::{figure_flags, KIND_AVATAR, KIND_HERO, KIND_UNIT};
    use crate::{Cell, JobTable, MapGrid};

    fn put(image: &mut [u8], slot: usize, kind: u16, id: u16, own: u32, other: u32) {
        let at = ACTIONS_AT + ACTION_SIZE * slot;
        image[at..at + 2].copy_from_slice(&kind.to_le_bytes());
        image[at + 2..at + 4].copy_from_slice(&id.to_le_bytes());
        image[at + 4..at + 8].copy_from_slice(&own.to_le_bytes());
        image[at + 8..at + 12].copy_from_slice(&other.to_le_bytes());
    }

    fn record(actions: &[(usize, u16, u16, u32, u32)]) -> Vec<u8> {
        let mut image = vec![0xFFu8; 691];
        for (slot, kind, id, own, other) in actions {
            put(&mut image, *slot, *kind, *id, *own, *other);
        }
        image
    }

    #[test]
    fn the_action_slots_are_read_from_the_record_image() {
        let image = record(&[
            (0, 10000, 1, 0, 0),
            (1, 9, 2461, 1000100, 1000020),
            (2, 25, 249, 999990, 1000020),
            (3, 0, 13, 0, 0),
        ]);
        let slots = actions_of(&image);
        assert_eq!(
            slots[0],
            FigureAction {
                kind: 10000,
                id: 1,
                self_until: 0,
                other_until: 0
            }
        );
        assert!(!slots[0].is_spell());
        assert!(slots[1].is_spell() && slots[2].is_spell());
        assert!(!slots[3].is_spell(), "a build action is type 0");
        assert_eq!(slots[1].id, 2461);
        assert_eq!(slots[1].self_until, 1000100);
        assert_eq!(slots[1].other_until, 1000020);
        assert_eq!(slots[4], FigureAction::empty());
        assert!(!slots[4].is_spell());
    }

    #[test]
    fn a_short_or_empty_image_gives_empty_slots() {
        assert!(actions_of(&[]).iter().all(|a| *a == FigureAction::empty()));
        let partial = vec![0u8; 182 + 12];
        let slots = actions_of(&partial);
        assert_eq!(slots[0].kind, 0, "slot 0 is the twelve bytes there are");
        assert!(!slots[0].is_spell());
        assert!(slots[1..].iter().all(|a| *a == FigureAction::empty()));
    }

    #[test]
    fn the_book_is_the_spell_ids_in_slot_order_and_the_stamps_follow() {
        let image = record(&[
            (0, 10000, 1, 5, 6),
            (1, 25, 249, 1000, 1200),
            (2, 9, 2461, 0, 1150),
            (3, 25, 249, 1300, 0),
            (4, 1, 0, 1000, 1000),
            (5, 0, 7, 0, 0),
        ]);
        let (book, recasts) = book_and_recasts(&actions_of(&image));
        assert_eq!(book, vec![249, 2461, 249], "spell 0 casts nothing");
        assert_eq!(
            recasts.spells.get(&249),
            Some(&1300),
            "the later stamp wins"
        );
        assert_eq!(recasts.spells.get(&2461), None, "a zero self stamp is none");
        assert_eq!(recasts.global, 1200);
    }

    #[test]
    fn only_a_unit_figure_takes_the_action_slots_and_an_empty_list_is_an_empty_bar() {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        for (index, task, unit) in [
            (1u16, KIND_UNIT, 833u16),
            (2, KIND_HERO, 0),
            (3, KIND_AVATAR, 0),
            (4, KIND_UNIT, 0),
        ] {
            w.insert(
                index,
                Figure {
                    owner: 1,
                    cell: Cell::new(index, 1),
                    unit_id: unit,
                    job: crate::job::JobRecord {
                        task,
                        ..crate::job::JobRecord::default()
                    },
                    ..Figure::default()
                },
            );
        }
        let image = record(&[
            (0, 10000, 1, 0, 0),
            (1, 9, 2461, 900, 950),
            (2, 25, 249, 0, 950),
        ]);
        let slots = actions_of(&image);
        assert!(w.adopt_action_slots(1, &slots));
        assert_eq!(w.spellbook(1), &[2461, 249]);
        let stamps = w.handlers.recasts.get(&1).unwrap();
        assert_eq!(stamps.spells.get(&2461), Some(&900));
        assert_eq!(stamps.global, 950);
        assert!(
            !w.adopt_action_slots(2, &slots),
            "a hero keeps its character's"
        );
        assert!(
            !w.adopt_action_slots(3, &slots),
            "the avatar keeps its character's"
        );
        assert!(
            !w.adopt_action_slots(4, &slots),
            "no unit row, no unit spells"
        );
        assert!(
            !w.adopt_action_slots(9, &slots),
            "a free slot takes nothing"
        );
        w.set_spellbook(1, vec![2461, 249]);
        assert!(w.adopt_action_slots(1, &actions_of(&vec![0xFFu8; 691])));
        assert!(
            w.spellbook(1).is_empty(),
            "an empty list of spells is an empty bar"
        );
        assert!(!w.handlers.recasts.contains_key(&1), "and no stamps");
        // A dead unit is still a figure with a unit row: its slots are read like any other's.
        w.figure_mut(1).unwrap().flags |= figure_flags::DEAD;
        assert!(w.adopt_action_slots(1, &slots));
        assert_eq!(w.spellbook(1), &[2461, 249]);
    }

    fn unit_world() -> World {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        w.handlers.spells.insert_row(super::super::SpellRow {
            id: 7,
            line: 9,
            ..super::super::SpellRow::default()
        });
        w.handlers.spells.insert_row(super::super::SpellRow {
            id: 8,
            line: 25,
            ..super::super::SpellRow::default()
        });
        w.insert(
            1,
            Figure {
                owner: 1,
                cell: Cell::new(1, 1),
                unit_id: 833,
                job: crate::job::JobRecord {
                    task: KIND_UNIT,
                    ..crate::job::JobRecord::default()
                },
                ..Figure::default()
            },
        );
        w
    }

    /// SPELL-01-50: a unit's bar and recast stamps are written into the action slots after its
    /// non-spell actions in order (weapons, build actions), AddAction takes the first empty slot
    /// and updates the bar while the recasts stay, and a full list refuses.
    #[test]
    fn the_unit_bar_materialises_and_add_action_takes_the_first_empty_slot() {
        let mut w = unit_world();
        w.set_spellbook(1, vec![7, 8]);
        let mut stamps = RecastStamps::default();
        stamps.spells.insert(7, 900);
        stamps.global = 950;
        w.handlers.recasts.insert(1, stamps.clone());
        if let Some(f) = w.figure_mut(1) {
            f.actions[0] = FigureAction {
                kind: 10000,
                id: 1,
                self_until: 0,
                other_until: 0,
            };
            f.actions[1] = FigureAction {
                kind: 0,
                id: 13,
                self_until: 0,
                other_until: 0,
            };
        }
        w.refresh_unit_actions(1);
        let slots = w.figure(1).unwrap().actions;
        assert_eq!(slots[0].kind, 10000);
        assert_eq!(slots[1].kind, 0, "the build action stays in order");
        assert_eq!(
            slots[2],
            FigureAction {
                kind: 9,
                id: 7,
                self_until: 900,
                other_until: 950
            }
        );
        assert_eq!(
            slots[3],
            FigureAction {
                kind: 25,
                id: 8,
                self_until: 0,
                other_until: 950
            }
        );
        assert_eq!(slots[4], FigureAction::empty());
        assert_eq!(w.figure_action(1, 2), Some(slots[2]));
        assert_eq!(w.figure_action(1, 15), None);
        assert!(w.add_figure_action(1, 25, 249));
        let after = w.figure(1).unwrap().actions;
        assert_eq!(
            after[4],
            FigureAction {
                kind: 25,
                id: 249,
                self_until: 0,
                other_until: 0
            }
        );
        assert_eq!(w.spellbook(1), &[7, 8, 249]);
        assert_eq!(w.handlers.recasts.get(&1), Some(&stamps), "recasts stay");
        // Fill the rest: the sixteenth action is refused.
        for n in 5..SLOTS {
            assert!(w.add_figure_action(1, 0, n as u16), "slot {n}");
        }
        assert!(!w.add_figure_action(1, 25, 250), "the list is full");
        assert_eq!(w.figure(1).unwrap().actions.len(), SLOTS);
    }

    /// SPELL-01-50: a record image's unit bar is written only when it differs, with the weapons
    /// and build actions kept, and a hero's or avatar's record is never touched.
    #[test]
    fn the_save_sync_writes_the_bar_into_the_record_once() {
        let mut w = unit_world();
        w.set_spellbook(1, vec![7]);
        let mut stamps = RecastStamps::default();
        stamps.spells.insert(7, 600);
        w.handlers.recasts.insert(1, stamps);
        let mut image = vec![0xFFu8; 691];
        let mut f = w.figure(1).unwrap().clone();
        f.actions[0] = FigureAction {
            kind: 10000,
            id: 1,
            self_until: 0,
            other_until: 0,
        };
        assert!(f.write_engine_record(&mut image));
        assert!(write_unit_bar(&w, &f, 1, &mut image), "the bar is new");
        let slots = actions_of(&image);
        assert_eq!(slots[0].kind, 10000);
        assert_eq!(slots[1].kind, 9);
        assert_eq!(slots[1].id, 7);
        assert_eq!(slots[1].self_until, 600);
        assert!(!write_unit_bar(&w, &f, 1, &mut image), "already there");
        // A hero's record keeps its own slots.
        let mut hero = f.clone();
        hero.job.task = KIND_HERO;
        let mut himage = vec![0xFFu8; 691];
        hero.write_engine_record(&mut himage);
        let before = himage.clone();
        assert!(!write_unit_bar(&w, &hero, 1, &mut himage));
        assert_eq!(himage, before);
    }
}
