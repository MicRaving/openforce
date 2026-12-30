// SPDX-License-Identifier: GPL-3.0-or-later
//! The figure-record fields a fresh save must fill in that the world leaves at zero
//! (SAVE-01-T6, FIG-STAT-T4).
//!
//! The figure chunk stores the whole engine record (SAVE-01-11), including fields the world
//! modelled only partly: the head, the action list, the ability slots, the scale and the creo row.
//! A world loaded from a save carries them; a world built from the map does not, so a fresh save
//! wrote them as zeros, and the original then drew every figure at scale 0, gave the hero no
//! ability slots and did not see the hero as the avatar. These are the values the engine gives a
//! figure when it creates it, read from the T-001 trace (the first record of every figure) and the
//! T-001 start save. (The head is a field of `Figure` since r64, so the writer fills the figure's
//! own word from the same source and the record carries it.)
//!
//! | record | field | engine value |
//! |---|---|---|
//! | `+180` u16 | head | creo row `Head`; the avatar: the hero block's head word |
//! | `+182` 15 x 12 | action list `{u16 type, u16 sub, u32, u32}` | all `0xFF`; entry 0 = `{10000, 1, 0, 0}` (the plain blow) for a figure that can strike |
//! | `+362` 10 x 3 | ability slots `{school, specialisation, level}` | all `0xFF`; the avatar: its hero block's slots |
//! | `+509` u8 | clan | the avatar: 28 |
//! | `+515` u16 | scale (percent) | creo row `Scaling`; the avatar: 100 |
//! | `+518` u16 | creo row id | the unit's `CreoID`; the avatar: 0 |
//! | job `+2` u8 | figure kind | the avatar 10, a merchant 17, any other unit 11 |
//! | job `+14` u16 | action of the job | `0xFFFF` (none) in all three job records |
//!
//! The figure kind is the byte the engine tests to find the avatar: the name getter (0x006FDECB)
//! takes the player's avatar name for kind 10 and a hero's name for kind 9; any other kind with
//! unit id 0 and race 0 falls back to localisation 7079, "Fallen Hero" (0x00967086), and the
//! loader (0x006B3600) re-checks the ability slots of a kind-10 record (0x006AE300).

use std::collections::{BTreeMap, BTreeSet};

use sf_data::Database;
use sf_game::savegame::SavedFigure;
use sf_game::{Figure, World};

/// Byte offsets in the 691-byte figure record.
const ACTIONS: usize = 182;
const ACTION_BYTES: usize = 15 * 12;
const ABILITIES: usize = 362;
const ABILITY_BYTES: usize = 10 * 3;
const SCALE: usize = 515;

/// The figure kind of the current job record (`+2`): the engine's avatar mark.
pub use sf_game::figure::KIND_AVATAR;
/// The kind of a unit the merchant table (2041) names.
pub const KIND_MERCHANT: u8 = 17;
/// The kind of every other unit-table figure.
pub const KIND_UNIT: u8 = 11;
/// The avatar's clan byte (`+509`) in the T-001 trace from its first tick and in every T-001 save.
pub const AVATAR_CLAN: u8 = 28;
/// The action entry a figure that can strike starts with: type 10000, sub-type 1.
const BLOW_ACTION: [u8; 4] = [0x10, 0x27, 0x01, 0x00];
/// The entry of a figure with a ranged weapon: type 0x2712 (the shot), sub-type 1, appended after
/// the blow (0x006FF9F5; COMBAT-01-09).
const SHOT_ACTION: [u8; 4] = [0x12, 0x27, 0x01, 0x00];
/// The entry of a figure with a second one-handed weapon: type 0x2711, sub-type 1.
const DUAL_ACTION: [u8; 4] = [0x11, 0x27, 0x01, 0x00];
/// Bytes of one action entry.
const ACTION_SIZE: usize = 12;
/// "No action" in a job record (`+14`): the job reset (0x006C4E70) writes 0xFFFF there.
pub use sf_game::figure::NO_ACTION;
/// The avatar's scale.
const AVATAR_SCALE: u16 = 100;
/// The avatar's head when the world never set a choice: the creation screen's first head, which
/// the T-001 sample carries (1, SAVE-01-17). Head 0 is not a head (chunk 2049's ids are 1..32).
const AVATAR_HEAD: u16 = 1;

/// Where the hero block (212 bytes) keeps the ability slots and the head word.
const BLOCK_ABILITIES: usize = 0x81;
const BLOCK_HEAD: usize = 0x9F;

/// What the creo and unit tables say about a unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct UnitLook {
    creo: u16,
    head: u16,
    scale: u16,
}

/// The tables the defaults are read from.
#[derive(Clone, Debug, Default)]
pub struct EngineDefaults {
    units: BTreeMap<u16, UnitLook>,
    merchants: BTreeSet<u16>,
}

impl EngineDefaults {
    /// Read the unit (2024), creo (2005) and merchant (2041) tables. Without a database every
    /// unit gets scale 100 and head 0.
    pub fn from_database(db: Option<&Database>) -> Self {
        let Some(db) = db else {
            return Self::default();
        };
        let mut creos: BTreeMap<u16, (u16, u16)> = BTreeMap::new();
        if let Some(t) = db.table(2005) {
            for r in t.iter() {
                if let Some(id) = r.u16("CreoID") {
                    creos.insert(
                        id,
                        (
                            r.u16("Head").unwrap_or(0),
                            r.u16("Scaling").unwrap_or(AVATAR_SCALE),
                        ),
                    );
                }
            }
        }
        let mut units = BTreeMap::new();
        if let Some(t) = db.table(2024) {
            for r in t.iter() {
                if let (Some(unit), Some(creo)) = (r.u16("UnitID"), r.u16("CreoID")) {
                    let (head, scale) = creos.get(&creo).copied().unwrap_or((0, AVATAR_SCALE));
                    units.insert(unit, UnitLook { creo, head, scale });
                }
            }
        }
        let merchants = db
            .table(2041)
            .map(|t| t.iter().filter_map(|r| r.u16("UnitID")).collect())
            .unwrap_or_default();
        Self { units, merchants }
    }

    /// The figure kind the engine gives a figure at creation.
    pub fn kind(&self, figure: &Figure, is_avatar: bool) -> u8 {
        if is_avatar {
            KIND_AVATAR
        } else if self.merchants.contains(&figure.unit_id) {
            KIND_MERCHANT
        } else {
            KIND_UNIT
        }
    }

    /// Fill the modelled fields the world leaves at zero with the engine's creation values: the
    /// figure kind of the current job, the avatar's clan, and the record scale (`+515`, the
    /// creature row's `Scaling` - the engine sets it when it creates the figure, so the sim and the
    /// record must agree on it: a record scale of 0 would draw the figure at nothing). A field the
    /// world has set is kept. The jobs' action words are the world's own: the engine's job reset
    /// writes "no action" there (0x006C4E70, `sf_game::figure::NO_ACTION`) and the sim's
    /// `start_idle` does the same, so the record carries what the world holds (SAVE-01-T18).
    pub fn apply_modelled(&self, figure: &mut Figure, is_avatar: bool) {
        // The creation list of the action slots (0x006FF9F5): a world figure whose slots were
        // never filled gets the same weapon entries a fresh save writes, so a loaded record and
        // the world that never left agree on the list (SAVE-01-T6, SPELL-01-07).
        if figure
            .actions
            .iter()
            .all(|a| *a == sf_game::spells::actions::FigureAction::empty())
        {
            let slots = sf_game::spells::actions::weapon_actions(figure, is_avatar);
            if slots
                .iter()
                .any(|a| *a != sf_game::spells::actions::FigureAction::empty())
            {
                figure.actions = slots;
            }
        }
        if figure.scale == 0 {
            figure.scale = if is_avatar {
                AVATAR_SCALE
            } else {
                self.units
                    .get(&figure.unit_id)
                    .map_or(AVATAR_SCALE, |look| look.scale)
            };
        }
        if figure.job.task == 0 {
            figure.job.task = self.kind(figure, is_avatar);
        }
        if is_avatar && figure.clan == 0 {
            figure.clan = AVATAR_CLAN;
        }
        // The head word (record +180): a unit's or hero's is the creature row's `Head`, which the
        // creation stores (0x006B6B30). A figure whose world never set one (an old save, a world
        // built by hand) takes the row's, so the record is not headless; the avatar's comes from
        // its hero block (`figrecord::record`) or, without a choice, the creation screen's first
        // head (the T-001 sample's 1, SAVE-01-17). 0 stays 0 when no row has one.
        if figure.head == 0 {
            figure.head = if is_avatar {
                AVATAR_HEAD
            } else {
                self.units.get(&figure.unit_id).map_or(0, |look| look.head)
            };
        }
    }

    /// A saved record for `figure`: the unmodelled fields at their creation values (from the
    /// tables, or for the avatar from its hero block), then every modelled field written over
    /// them with [`EngineDefaults::apply_modelled`] applied.
    pub fn record(&self, figure: &Figure, hero_block: Option<&[u8]>) -> SavedFigure {
        let is_avatar = hero_block.is_some();
        let mut saved = SavedFigure::blank();
        fill(&mut saved.image, ACTIONS, ACTION_BYTES, 0xFF);
        fill(&mut saved.image, ABILITIES, ABILITY_BYTES, 0xFF);
        let strikes = figure.melee.max_damage > 0 || figure.ranged.max_damage > 0;
        // The head word (record +180) is one of the figure's own fields now (r64): the writer sets
        // it here from the same source as before - the hero block's `+0x9F` for the avatar, the
        // creature row's `Head` for a unit - and `write_engine_record` puts it down.
        let mut head_word = figure.head;
        // The creature row word (record +518): the avatar's is 0; a unit's is decided below.
        let mut creo_word: u16 = 0;
        {
            if let Some(block) = hero_block {
                put(&mut saved.image, ACTIONS, &BLOW_ACTION);
                fill(&mut saved.image, ACTIONS + 4, 8, 0);
                if let Some(slots) = block.get(BLOCK_ABILITIES..BLOCK_ABILITIES + ABILITY_BYTES) {
                    put(&mut saved.image, ABILITIES, slots);
                }
                if let Some(head) = block
                    .get(BLOCK_HEAD..BLOCK_HEAD + 2)
                    .and_then(|b| <[u8; 2]>::try_from(b).ok())
                {
                    head_word = u16::from_le_bytes(head);
                }
                put(&mut saved.image, SCALE, &AVATAR_SCALE.to_le_bytes());
            } else {
                let look = self
                    .units
                    .get(&figure.unit_id)
                    .copied()
                    .unwrap_or(UnitLook {
                        creo: 0,
                        head: 0,
                        scale: AVATAR_SCALE,
                    });
                if strikes {
                    put(&mut saved.image, ACTIONS, &BLOW_ACTION);
                    fill(&mut saved.image, ACTIONS + 4, 8, 0);
                }
                head_word = look.head;
                put(&mut saved.image, SCALE, &look.scale.to_le_bytes());
                // The creature row word (record +518, runtime +0x208): the figure's own when its
                // world set one (a monument production's body keeps the rune creature it was made
                // from, which the unit row's `CreoID` 0 does not name), else the unit row's.
                creo_word = if figure.creature != 0 {
                    figure.creature
                } else {
                    look.creo
                };
            }
            // The second blow (0x2711) and the shot follow the first blow in the list; a figure
            // without the blow starts with them.
            let mut next = if hero_block.is_some() || strikes {
                ACTIONS + ACTION_SIZE
            } else {
                ACTIONS
            };
            for (wanted, entry) in [
                (figure.dual_wields, &DUAL_ACTION),
                (figure.shoots, &SHOT_ACTION),
            ] {
                if wanted {
                    put(&mut saved.image, next, entry);
                    fill(&mut saved.image, next + 4, 8, 0);
                    next += ACTION_SIZE;
                }
            }
        }
        let mut f = figure.clone();
        f.head = head_word;
        f.creature = creo_word;
        // The action list built above (the blow, the second blow, the shot) is the figure's own
        // slots now: the writer puts it back as it wrote it (SPELL-01-50).
        f.actions = sf_game::spells::actions::actions_of(&saved.image);
        self.apply_modelled(&mut f, is_avatar);
        f.write_engine_record(&mut saved.image);
        saved
    }

    /// The figure records of a world for a fresh save, by handle: every live figure, the avatar
    /// (`avatar`, with its hero block) marked as such.
    pub fn records(
        &self,
        world: &World,
        avatar: Option<u16>,
        hero_block: &[u8],
    ) -> BTreeMap<u16, SavedFigure> {
        world
            .figures()
            .filter(|(_, f)| !f.is_free())
            .map(|(h, f)| {
                let block = (Some(h) == avatar).then_some(hero_block);
                let mut saved = self.record(f, block);
                // A unit figure's bar and recast stamps ride in its action slots, as in the
                // original's records (SPELL-01-50).
                sf_game::spells::actions::write_unit_bar(world, f, h, &mut saved.image);
                (h, saved)
            })
            .collect()
    }
}

fn put(image: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(dst) = image.get_mut(at..at + bytes.len()) {
        dst.copy_from_slice(bytes);
    }
}

fn fill(image: &mut [u8], at: usize, len: usize, value: u8) {
    if let Some(dst) = image.get_mut(at..at + len) {
        dst.fill(value);
    }
}

/// The loader's ability-slot migration, collection half (0x006AE300, FIG-STAT-T5): the
/// record's slots of a known kind (1..7) whose level fits the kind's cap (4 for kinds 1/2,
/// 2 for kind 3, 3 for kinds 4..7), in record order. The engine then overwrites the whole
/// slot block with `0xFF`; ours keeps the loaded record bytes so an unchanged resave stays
/// the source file (SAVE-01 identity), the slots being unread by the sim (the hero block
/// carries the abilities).
pub(crate) fn collect_record_slots(image: &[u8]) -> Vec<[u8; 3]> {
    let mut collected = Vec::new();
    for i in 0..10 {
        let at = ABILITIES + 3 * i;
        let Some([kind, spec, level]) = image.get(at..at + 3) else {
            break;
        };
        let cap = match kind {
            1 | 2 => 4,
            3 => 2,
            4..=7 => 3,
            _ => continue,
        };
        if *level <= cap {
            collected.push([*kind, *spec, *level]);
        }
    }
    collected
}

/// The migration at a load (0x006B3600 calls 0x006AE300 for a record whose job task is 10,
/// the avatar): the collected slots become the hero's abilities when the player database
/// carried none (an older save whose hero block has no slots). The hero block's slots,
/// when present, stay the hero's.
pub(crate) fn migrate_avatar_slots(carry: &sf_game::savegame::Carry, world: &mut World) {
    let Some(handle) = world
        .figures()
        .find(|(_, f)| f.job.task == KIND_AVATAR)
        .map(|(h, _)| h)
    else {
        return;
    };
    let Some(saved) = carry.figures.get(&handle) else {
        return;
    };
    if world.xp.abilities(sf_game::avatar::HERO_OWNER).is_some() {
        return;
    }
    let collected = collect_record_slots(&saved.image);
    if !collected.is_empty() {
        let mut slots = collected;
        slots.resize(ABILITY_BYTES / 3, [0xFF; 3]);
        world.xp.set_abilities(sf_game::avatar::HERO_OWNER, slots);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_game::Cell;

    /// The creature row word (record +518, runtime +0x208), kept for the assertions.
    const CREO: usize = 518;

    fn figure(unit: u16) -> Figure {
        Figure {
            cell: Cell::new(10, 12),
            owner: if unit == 0 { 1 } else { 0 },
            unit_id: unit,
            ..Figure::default()
        }
    }

    #[test]
    fn the_avatar_record_carries_the_avatar_mark() {
        let mut block = vec![0u8; 212];
        block[BLOCK_ABILITIES..BLOCK_ABILITIES + 6].copy_from_slice(&[7, 0, 1, 7, 1, 1]);
        block[BLOCK_ABILITIES + 6..BLOCK_ABILITIES + ABILITY_BYTES].fill(0xFF);
        block[BLOCK_HEAD] = 3;
        let saved = EngineDefaults::default().record(&figure(0), Some(&block));
        let f = saved.figure().unwrap();
        assert_eq!(f.job.task, KIND_AVATAR);
        assert_eq!(f.clan, AVATAR_CLAN);
        // The action word is the world's own: a figure that has come into the world through the
        // idle reset carries "no action" (0xFFFF), and the record keeps it; a job with no action
        // that the world gave 0 stays 0 (SAVE-01-T18).
        assert_eq!(f.job.action_type, 0);
        let mut reset = figure(0);
        for job in [&mut reset.job, &mut reset.next_job, &mut reset.previous_job] {
            job.action_type = NO_ACTION;
        }
        let saved = EngineDefaults::default().record(&reset, Some(&block));
        assert_eq!(saved.figure().unwrap().job.action_type, NO_ACTION);
        assert_eq!(saved.figure().unwrap().next_job.action_type, NO_ACTION);
        let image = &saved.image;
        // The head word (record +180): the figure's own field, written from the block's `+0x9F`.
        assert_eq!(&image[180..182], &[3, 0]);
        assert_eq!(&image[ABILITIES..ABILITIES + 6], &[7, 0, 1, 7, 1, 1]);
        assert_eq!(
            &image[ACTIONS..ACTIONS + 12],
            &[0x10, 0x27, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert!(image[ACTIONS + 12..ACTIONS + ACTION_BYTES]
            .iter()
            .all(|b| *b == 0xFF));
        assert_eq!(&image[SCALE..SCALE + 2], &100u16.to_le_bytes());
        assert_eq!(&image[CREO..CREO + 2], &[0, 0]);
    }

    #[test]
    fn a_bowman_saves_the_shot_after_the_blow_and_loads_it_back() {
        let mut bowman = figure(928);
        bowman.melee.max_damage = 5;
        bowman.shoots = true;
        let saved = EngineDefaults::default().record(&bowman, None);
        assert_eq!(
            &saved.image[ACTIONS..ACTIONS + 24],
            &[0x10, 0x27, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x12, 0x27, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert!(saved.figure().unwrap().shoots);
        // A figure that only has a ranged block strikes too (`strikes`): the shot is still second.
        let mut thrower = figure(928);
        thrower.shoots = true;
        thrower.ranged.max_damage = 9;
        let saved = EngineDefaults::default().record(&thrower, None);
        assert_eq!(
            &saved.image[ACTIONS + 12..ACTIONS + 16],
            &[0x12, 0x27, 1, 0]
        );
        assert!(saved.figure().unwrap().shoots);
    }

    #[test]
    fn a_unit_is_kind_11_and_keeps_what_the_world_set() {
        let defaults = EngineDefaults::default();
        let mut f = figure(928);
        defaults.apply_modelled(&mut f, false);
        assert_eq!((f.job.task, f.clan), (KIND_UNIT, 0));
        let mut g = figure(928);
        g.job.task = 4;
        g.next_job.action_type = 0x2711;
        defaults.apply_modelled(&mut g, false);
        assert_eq!((g.job.task, g.next_job.action_type), (4, 0x2711));
        // No weapon: no action entry; no table: scale 100.
        let saved = defaults.record(&figure(928), None);
        assert!(saved.image[ACTIONS..ACTIONS + ACTION_BYTES]
            .iter()
            .all(|b| *b == 0xFF));
        assert_eq!(&saved.image[SCALE..SCALE + 2], &100u16.to_le_bytes());
    }

    #[test]
    fn the_slot_migration_collects_only_capped_known_kinds() {
        // 0x006AE300 (FIG-STAT-T5): kinds 1/2 cap at level 4, kind 3 at 2, kinds 4..7 at 3;
        // anything else (an unknown kind, an over-cap level, an empty slot) is dropped.
        let mut image = vec![0u8; 691];
        let slots: [[u8; 3]; 10] = [
            [1, 0, 4],
            [3, 1, 2],
            [3, 0, 3],
            [8, 0, 1],
            [0xFF; 3],
            [4, 2, 3],
            [5, 0, 4],
            [2, 3, 4],
            [0, 0, 0],
            [7, 0, 3],
        ];
        for (i, s) in slots.iter().enumerate() {
            image[ABILITIES + 3 * i..ABILITIES + 3 * i + 3].copy_from_slice(s);
        }
        let kept = collect_record_slots(&image);
        assert_eq!(
            kept,
            vec![[1, 0, 4], [3, 1, 2], [4, 2, 3], [2, 3, 4], [7, 0, 3]]
        );
    }
}
