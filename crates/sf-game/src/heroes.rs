// SPDX-License-Identifier: GPL-3.0-or-later
//! Rune heroes (HERO-01): the rune board, the hero records, summoning a hero at a monument, the
//! summoned hero's slot and what happens when it dies.
//!
//! A rune is an item of type 2 (chunk 2003 `ItemType1`; `ItemType2` 0 is a hero, 1..=6 a race's
//! workers) whose `CreoID` names a creature (chunk 2005). It lies in the player's rune page of
//! the inventory (database page `0x10`). Put on the rune board it becomes its board item (type 3,
//! the conversion table 2013): the five hero slots are database page `0x11` (slots 0..=4), the six
//! worker race slots pages `0x12..=0x17` (the profile reader 0x0059F930: `Hero1..5` and
//! `WorkerRace0..5`). A hero rune on the board has a hero record (DB chunk `0x7E4`, 0x95 bytes
//! per `(player, slot)`, loader 0x0064B290): the creature's level, head, name, base attributes
//! and abilities. Summoning (command `0xFB1`, 0x00756150 -> 0x006BA390) builds a figure of kind 9
//! from that record, queues it at a claimed monument and writes it into the player's hero slot
//! (player record `+0xC5`, five words); the monument pass (0x006BEC60) brings it out. A hero that
//! dies leaves the slot at once (0x006FF4DA), so the rune can summon it again.

use std::collections::BTreeMap;
use std::sync::Arc;

use sf_data::Database;

use crate::effects::EffectAt;
use crate::figure::{figure_flags, Cell, Figure};
use crate::rts::monument::{hero_place, Production, ProductionItem, MAX_QUEUE, POWER_UNIT};
use crate::stats::AttributeId;
use crate::world::World;

/// Hero slots on a rune board (page `0x11`, `Hero1..5`; `<Ctrl>slotRuneHero%u`, 0x009B9410).
pub const HERO_SLOTS: usize = 5;
/// Worker race slots on a rune board (pages `0x12..=0x17`, `WorkerRace0..5`).
pub const WORKER_SLOTS: usize = 6;
/// The figure kind of a summoned hero (`IsHero` 0x005BE500: kind 9; 0x006BA390 creates it so).
pub const KIND_HERO: u8 = 9;
/// What starting a hero's summoning takes from the rune power: 10 units (0x006BEC60 calls
/// 0x006A1C60 with 10 for a kind-9 figure).
pub const SUMMON_POWER: u32 = 10 * POWER_UNIT;
/// The length of the "hero appears" effect when the hero comes out (0x006BEC60: effect 10 with
/// length 0x14).
pub const APPEAR_TICKS: u32 = 20;

/// The melee block of a hero or avatar whose hand holds no weapon (0x006FF9F5, for a figure of
/// kind 9 or 10): damage 1..=4, reach 1..=1, speed 100, weapon type 2, material 2.
pub const BARE_HANDS: crate::figure::Weapon = crate::figure::Weapon {
    min_damage: 1,
    max_damage: 4,
    min_range: 1,
    max_range: 1,
    speed: 100,
    kind: 2,
    material: 2,
};

/// Database pages of the rune board (the profile reader 0x0059F930 writes `0x10` for the scrolls'
/// list, `0x11` for `Hero%u`, `0x12 + n` for `WorkerRace%u`).
pub mod page {
    /// The runes the player carries (items of type 2; SAVE-01-T4: chunk `0x7E3` slot 0).
    pub const RUNES: u8 = 0x10;
    /// The hero slots (chunk `0x7E3` slot 1).
    pub const HEROES: u8 = 0x11;
    /// The first worker race slot (chunk `0x7E3` slots 2..=7).
    pub const WORKERS: u8 = 0x12;
}

/// Item types of chunk 2003 `ItemType1` the board uses.
pub mod item_type {
    /// A rune in the inventory.
    pub const RUNE: u8 = 2;
    /// A rune on the board (the conversion table 2013 maps every rune to one).
    pub const BOARD: u8 = 3;
}

/// Effect types the summoning shows (`kGdEffectSummonHero` 9, `kGdEffectHeroAppears` 10).
pub mod effect_kind {
    pub const SUMMON_HERO: u16 = 9;
    pub const HERO_APPEARS: u16 = 10;
}

/// How many of the five hero slots a player may use at the avatar's level (the board's update
/// 0x009C12C0, from the hero block's level byte): one up to level 4, two from 5, three from 8,
/// four from 11 and all five from 16; the others are drawn disabled.
pub fn open_hero_slots(avatar_level: u8) -> usize {
    match avatar_level {
        0 => 0,
        1..=4 => 1,
        5..=7 => 2,
        8..=10 => 3,
        11..=15 => 4,
        _ => 5,
    }
}

/// `EquipMode` 1: every worn item goes back to the backpack. Every shipped hero but eleven.
pub const RETURNS_ALL: u8 = 1;
/// `EquipMode` 2: the items of worn slots 0, 2 and 5 are destroyed, the others go back.
pub const KEEPS_BUILT_IN: u8 = 2;

/// Whether the worn item of slot `at` goes back to the backpack when its hero's rune leaves the
/// board (0x00631730 over the mode 0x00645730 reads): any mode other than 1 and 2 destroys all.
pub fn worn_item_returns(equip_mode: u8, at: usize) -> bool {
    match equip_mode {
        RETURNS_ALL => true,
        KEEPS_BUILT_IN => !matches!(at, 0 | 2 | 5),
        _ => false,
    }
}

/// The gear a new hero of one of eleven creatures is dressed in when its rune is put on the
/// board, as `(worn slot, item)` (0x0062F290's creature switch). Their creature rows are exactly
/// the ones whose `EquipMode` is not 1.
pub fn built_in_gear(creo: u16) -> &'static [(usize, u16)] {
    match creo {
        1709 => &[(2, 4080)],
        1710 => &[(2, 4085), (1, 4088)],
        1727 => &[(2, 4086), (1, 4089)],
        1728 => &[(2, 4084), (1, 4087)],
        1729 => &[(2, 4083)],
        1730 => &[(2, 4082)],
        1731 => &[(2, 4081)],
        2319 => &[(2, 4802), (1, 7068)],
        2320 => &[(2, 4801)],
        2321 => &[(2, 4800)],
        2322 => &[(2, 4803), (1, 4804), (3, 4805)],
        _ => &[],
    }
}

/// The board place code of worker place `place` (0..=5): the window type times 16 plus 1, the
/// byte a race monument binds (RTS-01-44; the drop handler 0x009C3E70 builds the same one).
pub fn worker_place_code(place: u8) -> u8 {
    place.saturating_mul(16).saturating_add(1)
}

/// The worker slot of a rune's race (`ItemType2`: 1 human, 2 elf, 3 dwarf, 4 orc, 5 troll, 6 dark
/// elf). The board's slots run human, dwarf, elf, orc, troll, dark elf (`WorkerRace0..5`: the
/// kit files' comment, the order of the slot art `slotRuneRace0..5`). The engine knows exactly
/// these six rune races; a mod race's own numbering (7 and up, RACE-NEW 33) takes a free place
/// instead ([`HeroState::worker_place`]).
pub fn worker_slot_of_rune_race(race: u8) -> Option<usize> {
    match race {
        1 => Some(0),
        3 => Some(1),
        2 => Some(2),
        4 => Some(3),
        5 => Some(4),
        6 => Some(5),
        _ => None,
    }
}

/// The rune race (`ItemType2`) of an engine race (1 human, 2 dwarf, 3 elf, 4 troll, 5 orc, 6 dark
/// elf; RTS-01-02's two numberings).
pub fn rune_race_of(engine_race: u8) -> Option<u8> {
    match engine_race {
        1 => Some(1),
        2 => Some(3),
        3 => Some(2),
        4 => Some(5),
        5 => Some(4),
        6 => Some(6),
        _ => None,
    }
}

/// The attribute order of a hero record (chunk `0x7E4` `+0x55`, the same as the hero block's
/// base words `+0x65`): strength, stamina, dexterity, agility, charisma, wisdom, intelligence,
/// the four resistances and the three speeds. [MicRaving~AUTOSAVE: all five records equal their
/// creature rows in this order.]
pub const RECORD_STATS: [AttributeId; 14] = [
    AttributeId::Strength,
    AttributeId::Stamina,
    AttributeId::Dexterity,
    AttributeId::Agility,
    AttributeId::Charisma,
    AttributeId::Wisdom,
    AttributeId::Intelligence,
    AttributeId::ResistFire,
    AttributeId::ResistIce,
    AttributeId::ResistBlack,
    AttributeId::ResistMind,
    AttributeId::WalkSpeed,
    AttributeId::FightSpeed,
    AttributeId::CastSpeed,
];

/// The chunk 2005 column of each [`RECORD_STATS`] entry.
const CREO_COLUMNS: [&str; 14] = [
    "Strength",
    "Stamina",
    "Dexterity",
    "Agility",
    "Charisma",
    "Wisdom",
    "Intelligence",
    "ResistFire",
    "ResistIce",
    "ResistBlackMagic",
    "ResistMindMagic",
    "WalkSpeed",
    "FightSpeed",
    "CastSpeed",
];

/// Ability slots of a hero record (10 x `{school, specialisation, level}`, `0xFF` = empty).
pub const ABILITY_SLOTS: usize = 10;

/// A rune or board item (chunk 2003).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuneItem {
    pub id: u16,
    /// `ItemType1`: [`item_type::RUNE`] or [`item_type::BOARD`].
    pub kind: u8,
    /// `ItemType2`: 0 hero, 1..=6 the workers of a rune race.
    pub race: u8,
    pub creo: u16,
    /// The item's name (text 2016, language 1): what a hero record is called.
    pub name: String,
}

impl RuneItem {
    pub fn is_hero(&self) -> bool {
        self.race == 0
    }
}

/// What a hero's creature row gives (chunks 2005, 2006, 2067).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeroCreature {
    pub level: u8,
    pub race: u8,
    pub head: u16,
    /// 2005 `Flags` (bit 0 = female: the records of Nuala and Benvy carry 1).
    pub flags: u8,
    /// 2005 `CastTime`: the summoning time in ms.
    pub cast_ms: u32,
    /// 2005 `Scaling`.
    pub scaling: u16,
    /// 2005 `EquipMode`: what happens to the worn items when the hero's rune leaves the board
    /// ([`worn_item_returns`]).
    pub equip_mode: u8,
    /// The base words in [`RECORD_STATS`] order.
    pub bases: [u16; 14],
    /// 2006 rows `{SkillMajorID, SkillMinorID, SkillLevel}`, in table order, at most ten.
    pub abilities: Vec<[u8; 3]>,
    /// 2067 rows in `Count` order: the spells the hero casts.
    pub spells: Vec<u16>,
}

/// The hero tables: runes, their board items, and the creatures they name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeroCatalog {
    pub items: BTreeMap<u16, RuneItem>,
    /// Rune (type 2) -> board item (type 3), from chunk 2013.
    to_board: BTreeMap<u16, u16>,
    /// Board item -> rune.
    to_rune: BTreeMap<u16, u16>,
    pub creatures: BTreeMap<u16, HeroCreature>,
}

impl HeroCatalog {
    pub fn from_database(db: &Database) -> Self {
        let mut c = HeroCatalog::default();
        if let Some(t) = db.table(2003) {
            for r in t.iter() {
                let (Some(id), Some(kind)) = (r.u16("ItemID"), r.u8("ItemType1")) else {
                    continue;
                };
                if kind != item_type::RUNE && kind != item_type::BOARD {
                    continue;
                }
                let creo = r.u16("CreoID").unwrap_or(0);
                c.items.insert(
                    id,
                    RuneItem {
                        id,
                        kind,
                        race: r.u8("ItemType2").unwrap_or(0),
                        creo,
                        name: db.item_name(id).unwrap_or_default(),
                    },
                );
            }
        }
        if let Some(t) = db.table(2013) {
            for r in t.iter() {
                let (Some(from), Some(to)) = (r.u16("ItemID"), r.u16("NewItemID")) else {
                    continue;
                };
                let kinds = (
                    c.items.get(&from).map(|i| i.kind),
                    c.items.get(&to).map(|i| i.kind),
                );
                if kinds == (Some(item_type::RUNE), Some(item_type::BOARD)) {
                    c.to_board.insert(from, to);
                    c.to_rune.entry(to).or_insert(from);
                }
            }
        }
        let creos: std::collections::BTreeSet<u16> = c.items.values().map(|i| i.creo).collect();
        if let Some(t) = db.table(2005) {
            for r in t.iter() {
                let Some(id) = r.u16("CreoID").filter(|id| creos.contains(id)) else {
                    continue;
                };
                let mut bases = [0u16; 14];
                for (b, col) in bases.iter_mut().zip(CREO_COLUMNS) {
                    *b = r.i16(col).unwrap_or(0) as u16;
                }
                c.creatures.insert(
                    id,
                    HeroCreature {
                        level: r.u16("Level").unwrap_or(1).clamp(1, 255) as u8,
                        race: r.u8("Race").unwrap_or(0),
                        head: r.u16("Head").unwrap_or(0),
                        flags: r.u8("Flags").unwrap_or(0),
                        cast_ms: r.u32("CastTime").unwrap_or(0),
                        scaling: r.u16("Scaling").unwrap_or(100),
                        equip_mode: r.u8("EquipMode").unwrap_or(RETURNS_ALL),
                        bases,
                        ..HeroCreature::default()
                    },
                );
            }
        }
        if let Some(t) = db.table(2006) {
            for r in t.iter() {
                let Some(cr) = r.u16("CreoID").and_then(|id| c.creatures.get_mut(&id)) else {
                    continue;
                };
                if cr.abilities.len() < ABILITY_SLOTS {
                    cr.abilities.push([
                        r.u8("SkillMajorID").unwrap_or(0xFF),
                        r.u8("SkillMinorID").unwrap_or(0xFF),
                        r.u8("SkillLevel").unwrap_or(0),
                    ]);
                }
            }
        }
        if let Some(t) = db.table(2067) {
            let mut rows: Vec<(u16, u8, u16)> = t
                .iter()
                .filter_map(|r| Some((r.u16("CreoID")?, r.u8("Count")?, r.u16("SpellID")?)))
                .collect();
            rows.sort();
            for (creo, _, spell) in rows {
                if let Some(cr) = c.creatures.get_mut(&creo) {
                    cr.spells.push(spell);
                }
            }
        }
        c
    }

    pub fn item(&self, id: u16) -> Option<&RuneItem> {
        self.items.get(&id)
    }

    /// The board item a rune becomes (2013).
    pub fn board_item_of(&self, rune: u16) -> Option<u16> {
        self.to_board.get(&rune).copied()
    }

    /// The rune a board item goes back to.
    pub fn rune_of(&self, board: u16) -> Option<u16> {
        self.to_rune.get(&board).copied()
    }

    pub fn creature(&self, creo: u16) -> Option<&HeroCreature> {
        self.creatures.get(&creo)
    }

    /// The hero record a hero rune (or its board item) makes: the creature's level, head, base
    /// words and abilities and the board item's name.
    pub fn record_for(&self, item: u16) -> Option<HeroRecord> {
        let board = self.board_item_of(item).unwrap_or(item);
        let named = self.item(board).or_else(|| self.item(item))?;
        if !named.is_hero() {
            return None;
        }
        let cr = self.creature(named.creo)?;
        let mut abilities = [[0xFF; 3]; ABILITY_SLOTS];
        for (slot, a) in abilities.iter_mut().zip(&cr.abilities) {
            *slot = *a;
        }
        Some(HeroRecord {
            creo: named.creo,
            level: cr.level,
            head: u8::try_from(cr.head).unwrap_or(0),
            byte4: 0,
            name: named.name.clone(),
            stats: cr.bases,
            scaling: cr.scaling,
            abilities,
            flags: u32::from(cr.flags),
        })
    }
}

/// A hero record (DB chunk `0x7E4` v3: `u32 player, u16 slot`, then these 0x95 bytes; loader
/// 0x0064B290, writer 0x00651C00).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeroRecord {
    /// `+0x00`: the creature (2005).
    pub creo: u16,
    /// `+0x02`: the hero's level (the creature's).
    pub level: u8,
    /// `+0x03`: the head (2005 `Head`).
    pub head: u8,
    /// `+0x04`: 0 in every record measured.
    pub byte4: u8,
    /// `+0x05`: 40 UTF-16 units, the name as the board item shows it.
    pub name: String,
    /// `+0x55`: the base words in [`RECORD_STATS`] order.
    pub stats: [u16; 14],
    /// `+0x71`: 100 in every record measured (2005 `Scaling`, draft).
    pub scaling: u16,
    /// `+0x73`: ten ability slots.
    pub abilities: [[u8; 3]; ABILITY_SLOTS],
    /// `+0x91`: the creature's flags (bit 0 = female).
    pub flags: u32,
}

impl HeroRecord {
    pub fn female(&self) -> bool {
        self.flags & 1 != 0
    }
}

/// A player's rune board: the board items in the hero slots and the worker race slots (0 =
/// empty).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuneBoard {
    pub heroes: [u16; HERO_SLOTS],
    pub workers: [u16; WORKER_SLOTS],
}

impl RuneBoard {
    /// Put every worker rune of one of the six engine races in its race's own place
    /// ([`worker_slot_of_rune_race`]), the only one the engine takes it in (0x00628A20's page and
    /// subtype test). OpenForce saves from before SAVE-01-80 stored the orc, troll and dark elf runes
    /// under each other's page; this sorts such a board and leaves a right one as it is. A rune of
    /// a mod race keeps its place unless an engine race's rune needs it, then takes a free one.
    pub fn settle_workers(&mut self, catalog: &HeroCatalog) {
        let home = |item: u16| {
            catalog
                .items
                .get(&item)
                .and_then(|i| worker_slot_of_rune_race(i.race))
        };
        let mut settled = [0u16; WORKER_SLOTS];
        let mut rest = Vec::new();
        for (at, item) in self
            .workers
            .into_iter()
            .enumerate()
            .filter(|(_, i)| *i != 0)
        {
            match home(item).and_then(|place| settled.get_mut(place)) {
                Some(cell) if *cell == 0 => *cell = item,
                _ => rest.push((at, item)),
            }
        }
        for (at, item) in rest {
            let free = settled.get(at).is_some_and(|i| *i == 0);
            let place = if free {
                Some(at)
            } else {
                settled.iter().position(|i| *i == 0)
            };
            if let Some(cell) = place.and_then(|p| settled.get_mut(p)) {
                *cell = item;
            }
        }
        self.workers = settled;
    }
}

/// A place on the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BoardSlot {
    Hero(u8),
    Worker(u8),
}

impl BoardSlot {
    /// The database page and slot the board item lies on.
    pub fn page_slot(self) -> (u8, u16) {
        match self {
            BoardSlot::Hero(i) => (page::HEROES, u16::from(i)),
            BoardSlot::Worker(i) => (page::WORKERS + i, 0),
        }
    }
}

/// Why a rune could not be put on or taken off the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuneError {
    NoCatalog,
    /// The item is not a rune with a board item.
    NotARune,
    /// The player carries no such rune.
    NotCarried,
    /// A hero slot beyond [`open_hero_slots`] (drawn disabled).
    SlotClosed,
    /// A hero rune on a worker slot, a worker rune on a hero slot or on another race's slot.
    WrongSlot,
    /// The slot's hero is summoned and alive (the board's message 0x1BAA).
    HeroSummoned,
    /// Nothing lies on the slot.
    Empty,
    /// The backpack has no room for the hero's worn items (HERO-01-17).
    NoRoom,
    /// The avatar does not meet the rune's requirement rows (the equip check of the drop; the
    /// answer 0x1F4D with reason 13).
    Requirements,
    /// A hero place already holds a hero of the same creature.
    AlreadyOnBoard,
    /// A claimed monument binds the worker place (the board's message 0x1B9C).
    Bound,
}

/// Why a summoning was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummonError {
    NoSuchMonument,
    /// The player does not hold the monument (0x006B9380).
    NotOwner,
    /// The monument queues [`MAX_QUEUE`] already (0x006B9380).
    QueueFull,
    /// No hero rune lies on the slot.
    NoRune,
    /// The slot's hero is summoned (0x00756150: the player's hero slot is not 0).
    AlreadySummoned,
    NoFreeSlot,
}

/// Why an equip did not happen (the equip command 0x0062AB90).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EquipError {
    /// The figure is no character, the item is not carried or the world has no unit table.
    Invalid,
    /// The equip check failed: the engine refuses the move, the item stays where it was
    /// (the answer 0x1F4D carries reason 13; there is no penalty, ITEM-01-5).
    Requirements,
    /// The destination slot does not take the item's sub-category (0x0062AB90's inner switch:
    /// a shield dropped on the right hand, a robe on the legs, r63 item 9). No move.
    Slot,
    /// The item taken off found no free slot on its page (the 0xFFF test at 0x0062AD00, the
    /// answer's reason 8).
    NoRoom,
}

/// Something the heroes did, for the UI and the tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeroEvent {
    Placed {
        player: u16,
        slot: BoardSlot,
        item: u16,
    },
    Taken {
        player: u16,
        slot: BoardSlot,
        item: u16,
    },
    Summoning {
        player: u16,
        slot: u8,
        figure: u16,
    },
    Appeared {
        player: u16,
        slot: u8,
        figure: u16,
    },
    Died {
        player: u16,
        slot: u8,
        figure: u16,
    },
}

/// The heroes' part of the world.
#[derive(Clone, Debug, Default)]
pub struct HeroState {
    pub catalog: Option<Arc<HeroCatalog>>,
    /// Each player's rune board.
    pub boards: BTreeMap<u16, RuneBoard>,
    /// The hero records by `(player, hero slot)`.
    pub records: BTreeMap<(u16, u8), HeroRecord>,
    /// The player's hero slots (player record `+0xC5`): the figure summoned from each, from the
    /// moment it is queued until it dies.
    pub summoned: BTreeMap<(u16, u8), u16>,
    /// The worn items of each character `(player, character)`: 0 the avatar, `k + 1` the hero of
    /// slot `k` (DB chunk `0x7DA` slot = character, rows `{slot, item}`), what a summoned hero
    /// wears (the client's template carries 16 item words, 0x006BA390).
    pub equipment: BTreeMap<(u16, u8), [u16; 16]>,
    /// The memorised spells of each character `(player, character)`: ten slots of spell items
    /// (DB chunk `0x7DB`, SPELL-01-25); the character's spell bar.
    pub memory: BTreeMap<(u16, u8), [u16; crate::spellmemory::MEMORY_SLOTS]>,
    pub events: Vec<HeroEvent>,
}

impl crate::sync::SyncHash for HeroState {
    fn sync_hash(&self, h: &mut crate::sync::SyncHasher) {
        let HeroState {
            // The rune and hero tables of the install.
            catalog: _catalog,
            boards,
            records,
            summoned,
            equipment,
            memory,
            // Output buffer (Subsystem::Outputs).
            events: _events,
        } = self;
        h.debug(boards);
        h.debug(records);
        h.debug(summoned);
        h.debug(equipment);
        h.debug(memory);
    }

    fn sync_outputs(&self, h: &mut crate::sync::SyncHasher) {
        h.debug(&self.events);
    }
}

impl HeroState {
    pub fn board(&self, player: u16) -> RuneBoard {
        self.boards.get(&player).copied().unwrap_or_default()
    }

    pub fn take_events(&mut self) -> Vec<HeroEvent> {
        std::mem::take(&mut self.events)
    }

    /// The board item for the workers of a rune race: the first worker place whose item's
    /// `ItemType2` is `rune_race` (the client asks the board, 0x00624B90 / 0x00624FE0). The
    /// caller resolves the race to its rune numbering first: [`rune_race_of`] for the six
    /// shipped races, the race row's `RuneRace` for a mod race ([`World::rune_race`]).
    pub fn worker_item(&self, player: u16, rune_race: u8) -> Option<u16> {
        let catalog = self.catalog.as_ref()?;
        self.board(player)
            .workers
            .iter()
            .copied()
            .filter(|i| *i != 0)
            .find(|i| catalog.item(*i).is_some_and(|it| it.race == rune_race))
    }

    /// The worker place a rune of `rune_race` belongs on (`WorkerRace0..5`, HERO-01-01): the
    /// engine's own place for the six shipped rune races, and for a rune race the engine's six
    /// places do not know (a mod race's, RACE-NEW 33) the place that already holds its rune,
    /// else the first free place. `None` when every place is taken.
    pub fn worker_place(&self, player: u16, rune_race: u8) -> Option<usize> {
        if rune_race == 0 {
            // A hero rune (race 0) takes no worker place.
            return None;
        }
        if let Some(place) = worker_slot_of_rune_race(rune_race) {
            return Some(place);
        }
        let board = self.board(player);
        (0..WORKER_SLOTS)
            .find(|place| {
                board
                    .workers
                    .get(*place)
                    .copied()
                    .filter(|item| *item != 0)
                    .and_then(|item| self.catalog.as_ref().and_then(|c| c.item(item)))
                    .is_some_and(|item| item.race == rune_race)
            })
            .or_else(|| board.workers.iter().position(|item| *item == 0))
    }

    /// Whether a worker place takes a rune of `rune_race`: the engine's own place for the six
    /// shipped rune races (a drop there swaps the old item back to the rune page), or for a mod
    /// race the one place [`HeroState::worker_place`] names, so every peer agrees on it.
    pub fn worker_place_fits(&self, player: u16, rune_race: u8, place: usize) -> bool {
        if let Some(own) = worker_slot_of_rune_race(rune_race) {
            return own == place;
        }
        self.worker_place(player, rune_race) == Some(place)
    }
}

impl World {
    /// The avatar's level of a player (the hero block's level byte), 1 without an avatar.
    pub fn avatar_level(&self, player: u16) -> u8 {
        self.avatar_of(player)
            .and_then(|i| self.figure(i))
            .map_or(1, |f| f.level)
    }

    /// How many hero slots the player may use now ([`open_hero_slots`]).
    pub fn open_hero_slots_of(&self, player: u16) -> usize {
        open_hero_slots(self.avatar_level(player))
    }

    /// The rune race (`ItemType2`) a race's workers and plans carry: the race table's row when it
    /// has one (RACE-NEW 33, `RuneRace`; the six shipped defaults are the engine's own numbers),
    /// else the engine's hard-coded numbering ([`rune_race_of`], RTS-01-02).
    pub fn rune_race(&self, race: u8) -> Option<u8> {
        self.rts
            .catalog
            .as_ref()
            .and_then(|c| c.rune_race(race))
            .or_else(|| rune_race_of(race))
    }

    /// The board item the workers of a race are made from: the race's rune race
    /// ([`World::rune_race`]) resolved to the player's worker place of it
    /// ([`HeroState::worker_item`]).
    pub fn worker_item(&self, player: u16, race: u8) -> Option<u16> {
        let rune_race = self.rune_race(race)?;
        self.heroes.worker_item(player, rune_race)
    }

    /// Set a player's rune board from a starter kit's `[Runeboard]` (HERO-01-02): each item on
    /// its slot, a rune given as its board item (2013; the Greyfell start save holds board item
    /// 796 on page `0x12` where the kits name rune 781), and the hero slots' records.
    pub fn start_rune_board(&mut self, player: u16, kit: &[(BoardSlot, u16)]) {
        let catalog = self.heroes.catalog.clone();
        let mut board = self.heroes.board(player);
        for &(slot, item) in kit {
            let item = catalog
                .as_ref()
                .and_then(|c| c.board_item_of(item))
                .unwrap_or(item);
            match slot {
                BoardSlot::Hero(i) => {
                    if let Some(cell) = board.heroes.get_mut(usize::from(i)) {
                        *cell = item;
                    }
                    if let Some(record) = catalog.as_ref().and_then(|c| c.record_for(item)) {
                        self.heroes.records.insert((player, i), record);
                    }
                }
                BoardSlot::Worker(i) => {
                    if let Some(cell) = board.workers.get_mut(usize::from(i)) {
                        *cell = item;
                    }
                }
            }
        }
        self.heroes.boards.insert(player, board);
    }

    /// The live hero summoned from a slot, if any.
    pub fn summoned_hero(&self, player: u16, slot: u8) -> Option<u16> {
        self.heroes.summoned.get(&(player, slot)).copied()
    }

    /// Whether the rune board offers a hero on `slot` at all: the monument's own button test
    /// (`0x00A4D740` reads the slot's record and needs its template id; the record comes from the
    /// rune on the board). A hero already summoned or a full queue does **not** grey the button -
    /// the summon answers those itself with the failure message `0x1F51` (`0x006261B0`), so only
    /// an empty place is grey (r63, item 18).
    pub fn can_summon_hero(&self, player: u16, slot: u8) -> bool {
        usize::from(slot) < HERO_SLOTS
            && self
                .heroes
                .board(player)
                .heroes
                .get(usize::from(slot))
                .copied()
                .unwrap_or(0)
                != 0
    }

    /// The `(player, slot)` a figure was summoned from.
    pub fn hero_slot_of(&self, figure: u16) -> Option<(u16, u8)> {
        self.heroes
            .summoned
            .iter()
            .find(|(_, f)| **f == figure)
            .map(|(k, _)| *k)
    }

    /// The hero record of a summoned figure.
    pub fn hero_record_of(&self, figure: u16) -> Option<&HeroRecord> {
        let key = self.hero_slot_of(figure)?;
        self.heroes.records.get(&key)
    }

    /// Whether one of the player's hero places already holds a hero of `creo`: the board drop's
    /// guard (`0x00649000`, HERO-01-19 point 3), so no creature sits on two hero places.
    pub fn hero_creature_on_board(&self, player: u16, creo: u16) -> bool {
        self.heroes
            .records
            .iter()
            .any(|((p, _), r)| *p == player && r.creo == creo)
    }

    /// Put a rune the player carries on the board (the board's drop 0x009C3E70 and the equip
    /// command 0x0062AB90, pages 0x11..=0x17; HERO-01-19). A hero rune goes to an
    /// open hero slot ([`open_hero_slots`]) whose hero is not summoned, a worker rune to its
    /// race's place that no monument binds; either must pass the avatar's equip check, and no
    /// creature may sit on two hero places. The rune leaves the rune page and its board item
    /// (2013) takes the slot; a board item already there goes back to the rune page as its rune.
    /// A hero rune makes the slot's hero record, spell memory and built-in gear from its
    /// creature.
    pub fn place_rune(&mut self, player: u16, rune: u16, slot: BoardSlot) -> Result<(), RuneError> {
        let catalog = self.heroes.catalog.clone().ok_or(RuneError::NoCatalog)?;
        let item = catalog.item(rune).ok_or(RuneError::NotARune)?;
        let board_item = catalog.board_item_of(rune).ok_or(RuneError::NotARune)?;
        match slot {
            BoardSlot::Hero(i) => {
                if !item.is_hero() {
                    return Err(RuneError::WrongSlot);
                }
                if usize::from(i) >= self.open_hero_slots_of(player) {
                    return Err(RuneError::SlotClosed);
                }
                if self.summoned_hero(player, i).is_some() {
                    return Err(RuneError::HeroSummoned);
                }
            }
            BoardSlot::Worker(i) => {
                if !self
                    .heroes
                    .worker_place_fits(player, item.race, usize::from(i))
                {
                    return Err(RuneError::WrongSlot);
                }
                if self.places_holding(player, worker_place_code(i)) != 0 {
                    return Err(RuneError::Bound);
                }
            }
        }
        let level = self.avatar_level(player);
        if let Some(rules) = self.loot.catalog.as_ref() {
            let abilities = self.xp.abilities(player).unwrap_or(&[]);
            if !rules.items.requirements_met(rune, level, abilities) {
                return Err(RuneError::Requirements);
            }
        }
        if matches!(slot, BoardSlot::Hero(_)) && self.hero_creature_on_board(player, item.creo) {
            return Err(RuneError::AlreadyOnBoard);
        }
        let mut inv = self.loot.inventory(player).cloned().unwrap_or_default();
        let at = inv
            .entries
            .iter()
            .position(|e| e.item == rune && matches!(e.page, 0 | page::RUNES))
            .ok_or(RuneError::NotCarried)?;
        let entry = inv.entries.get_mut(at).ok_or(RuneError::NotCarried)?;
        if entry.count > 1 {
            entry.count -= 1;
        } else {
            inv.remove_at(at);
        }
        let mut board = self.heroes.board(player);
        let cell = match slot {
            BoardSlot::Hero(i) => board.heroes.get_mut(usize::from(i)),
            BoardSlot::Worker(i) => board.workers.get_mut(usize::from(i)),
        }
        .ok_or(RuneError::WrongSlot)?;
        let old = std::mem::replace(cell, board_item);
        if old != 0 {
            if let Some(back) = catalog.rune_of(old) {
                inv.put(back, 1, page::RUNES, |_| page::RUNES);
            }
        }
        // A hero rune swapped out leaves its clothes in the backpack (HERO-01-17).
        let worn = match slot {
            BoardSlot::Hero(i) if old != 0 => self.release_worn(&mut inv, player, i)?,
            _ => None,
        };
        self.loot.set_inventory(player, inv);
        self.heroes.boards.insert(player, board);
        if let (BoardSlot::Hero(_), Some(character)) = (slot, worn) {
            self.heroes.equipment.insert((player, character), [0; 16]);
        }
        if let BoardSlot::Hero(i) = slot {
            self.heroes.records.remove(&(player, i));
            if let Some(record) = catalog.record_for(board_item) {
                self.heroes.records.insert((player, i), record);
            }
            self.new_hero_on_place(player, i, item.creo);
        }
        self.heroes.events.push(HeroEvent::Placed {
            player,
            slot,
            item: board_item,
        });
        Ok(())
    }

    /// The character store of a hero just put on place `place` (0x0062F290): its spell memory
    /// holds the creature's spells (2067), each at its place in the list as the spell item it
    /// installs (a spell without one leaves the row empty), and one of the eleven creatures is
    /// dressed in its [`built_in_gear`].
    pub(crate) fn new_hero_on_place(&mut self, player: u16, place: u8, creo: u16) {
        let character = place.saturating_add(1);
        let spells = self
            .heroes
            .catalog
            .as_ref()
            .and_then(|c| c.creature(creo))
            .map(|c| c.spells.clone())
            .unwrap_or_default();
        let mut memory = [0u16; crate::spellmemory::MEMORY_SLOTS];
        for (cell, spell) in memory.iter_mut().zip(&spells) {
            *cell = self.book_item_of_spell(*spell).unwrap_or(0);
        }
        if memory.iter().any(|m| *m != 0) {
            self.heroes.memory.insert((player, character), memory);
        } else {
            self.heroes.memory.remove(&(player, character));
        }
        let gear = built_in_gear(creo);
        if !gear.is_empty() {
            let worn = self
                .heroes
                .equipment
                .entry((player, character))
                .or_insert([0; 16]);
            for &(at, item) in gear {
                if let Some(cell) = worn.get_mut(at) {
                    *cell = item;
                }
            }
        }
    }

    /// Take off the worn set of the hero on board place `place`: what its creature's `EquipMode`
    /// returns goes into `inv`, the rest is destroyed ([`worn_item_returns`]). Returns the
    /// character whose set it was (`None` when it wore nothing); the caller clears the store once
    /// the whole change goes through. All or nothing: a backpack with no room for a returned
    /// piece refuses the change ([`RuneError::NoRoom`]).
    fn release_worn(
        &self,
        inv: &mut crate::loot::Inventory,
        player: u16,
        place: u8,
    ) -> Result<Option<u8>, RuneError> {
        let character = place.saturating_add(1);
        let Some(worn) = self.heroes.equipment.get(&(player, character)).copied() else {
            return Ok(None);
        };
        let mode = self
            .heroes
            .records
            .get(&(player, place))
            .and_then(|r| {
                let catalog = self.heroes.catalog.as_ref()?;
                catalog.creature(r.creo)
            })
            .map_or(RETURNS_ALL, |c| c.equip_mode);
        let mut any = false;
        for (at, item) in worn.into_iter().enumerate().filter(|(_, i)| *i != 0) {
            any = true;
            if !worn_item_returns(mode, at) {
                continue;
            }
            let page = self.page_of_item(item);
            if inv.put(item, 1, page, |i| self.page_of_item(i)).is_none() {
                return Err(RuneError::NoRoom);
            }
        }
        Ok(any.then_some(character))
    }

    /// Take a board item back into the rune page as its rune (the board's pick-up, 0x009C44D0).
    /// Refused while a hero place's hero is summoned (message 0x1BAA) and while a monument binds
    /// a worker place (0x1B9C). A hero's record and spell memory go with it.
    pub fn take_rune(&mut self, player: u16, slot: BoardSlot) -> Result<u16, RuneError> {
        let catalog = self.heroes.catalog.clone().ok_or(RuneError::NoCatalog)?;
        match slot {
            BoardSlot::Hero(i) => {
                if self.summoned_hero(player, i).is_some() {
                    return Err(RuneError::HeroSummoned);
                }
            }
            BoardSlot::Worker(i) => {
                if self.places_holding(player, worker_place_code(i)) != 0 {
                    return Err(RuneError::Bound);
                }
            }
        }
        let mut board = self.heroes.board(player);
        let cell = match slot {
            BoardSlot::Hero(i) => board.heroes.get_mut(usize::from(i)),
            BoardSlot::Worker(i) => board.workers.get_mut(usize::from(i)),
        }
        .ok_or(RuneError::WrongSlot)?;
        let item = std::mem::take(cell);
        if item == 0 {
            return Err(RuneError::Empty);
        }
        let rune = catalog.rune_of(item).unwrap_or(item);
        let mut inv = self.loot.inventory(player).cloned().unwrap_or_default();
        inv.put(rune, 1, page::RUNES, |_| page::RUNES);
        // The hero that leaves the board takes its clothes off: the worn set goes back into the
        // backpack (HERO-01-17), so the next rune on the place starts naked.
        let worn = match slot {
            BoardSlot::Hero(i) => self.release_worn(&mut inv, player, i)?,
            BoardSlot::Worker(_) => None,
        };
        self.loot.set_inventory(player, inv);
        self.heroes.boards.insert(player, board);
        if let BoardSlot::Hero(i) = slot {
            self.heroes.records.remove(&(player, i));
            self.heroes.memory.remove(&(player, i.saturating_add(1)));
            if let Some(character) = worn {
                self.heroes.equipment.insert((player, character), [0; 16]);
            }
        }
        self.heroes
            .events
            .push(HeroEvent::Taken { player, slot, item });
        Ok(rune)
    }

    /// `0xFB1`: summon the hero of board slot `slot` at monument `object` (0x00756150,
    /// 0x006B9380, 0x006BA390). The player must hold the monument, it must queue fewer than
    /// [`MAX_QUEUE`], a hero rune must lie on the slot and the slot's hero must not be summoned.
    /// The figure is made from the slot's hero record (kind 9, the record's level and base
    /// words, the character's worn items), waits inside the monument and goes into the player's
    /// hero slot now; the monument pass brings it out. A hero creature has no race, so no
    /// population cap applies (0x006B9380 tests the cap for a creature of a race only).
    pub fn summon_hero(&mut self, player: u16, object: u16, slot: u8) -> Result<u16, SummonError> {
        let m = self
            .rts
            .monuments
            .get(&object)
            .ok_or(SummonError::NoSuchMonument)?;
        if m.owner != player {
            return Err(SummonError::NotOwner);
        }
        if m.queue.len() >= MAX_QUEUE {
            return Err(SummonError::QueueFull);
        }
        if self.heroes.board(player).heroes.get(usize::from(slot)) == Some(&0)
            || usize::from(slot) >= HERO_SLOTS
        {
            return Err(SummonError::NoRune);
        }
        if self.summoned_hero(player, slot).is_some() {
            return Err(SummonError::AlreadySummoned);
        }
        let record = self.hero_record_for_slot(player, slot)?;
        let mut figure = self.hero_figure(player, slot, &record);
        // The hero's board place: the monument window binds it to the monument with the
        // summoning (0xFBE, 0x00A4EDD0) and the order hands it to the figure (0x006BA390 ->
        // 0x006B6FB0) - RTS-01-44.
        let place = hero_place(slot);
        figure.board_place = place;
        self.wait_inside_monument(&mut figure);
        let index = self.free_slot().ok_or(SummonError::NoFreeSlot)?;
        self.insert(index, figure);
        let spells = self
            .heroes
            .catalog
            .as_ref()
            .and_then(|c| c.creature(record.creo))
            .map(|c| c.spells.clone())
            .unwrap_or_default();
        if !spells.is_empty() {
            self.set_spellbook(index, spells.clone());
        }
        self.hero_spell_memory(player, slot, index, &spells);
        self.heroes.summoned.insert((player, slot), index);
        if let Some(m) = self.rts.monuments.get_mut(&object) {
            m.queue.push_back(Production {
                figure: index,
                item: ProductionItem::Hero(slot),
                creo: record.creo,
                tag: place,
            });
        }
        self.bind_monument_place(player, object, place);
        self.heroes.events.push(HeroEvent::Summoning {
            player,
            slot,
            figure: index,
        });
        Ok(index)
    }

    /// The character-sheet sync's pass for a **hero** (0x00630340 -> 0x00624630, read r65): it
    /// walks the character's ten ability slots in table order and calls the auto-learn for every
    /// level `1..=the slot's level`. A combat school (1 light, 2 heavy, 3 ranged) has a table
    /// entry, the magic schools (4..7) none; the art is installed in *that character's* page-9
    /// book at its lowest free slot when it is not there yet. A hero's book is the character's
    /// memory in our model (`0x7DB`, what [`World::hero_spell_memory`] fills), so the art item
    /// goes into the lowest free memory slot and the bar is rebuilt. Returns the item ids added,
    /// in table order.
    pub fn hero_ability_spells(&mut self, player: u16, slot: u8, figure: u16) -> Vec<u16> {
        let Some(record) = self.heroes.records.get(&(player, slot)) else {
            return Vec::new();
        };
        let abilities = record.abilities;
        let mut wanted: Vec<u16> = Vec::new();
        for [ability, _specialisation, level] in abilities {
            if ability == 0xFF {
                continue;
            }
            for reached in 1..=level {
                if let Some(item) = crate::spells::combat_art_item(ability, reached) {
                    if !wanted.contains(&item) {
                        wanted.push(item);
                    }
                }
            }
        }
        if wanted.is_empty() {
            return Vec::new();
        }
        let character = slot.saturating_add(1);
        let mut memory = self.spell_memory(player, character);
        let mut added = Vec::new();
        for item in wanted {
            if memory.contains(&item) {
                continue;
            }
            if let Some(free) = memory.iter_mut().find(|held| **held == 0) {
                *free = item;
                added.push(item);
            }
        }
        if !added.is_empty() {
            self.set_spell_memory(player, character, Some(figure), memory);
        }
        added
    }

    /// The summoned hero's spell memory (character `slot + 1`, DB `0x7DB`, HERO-01-11): a memory
    /// the character already has (a save, an earlier summon) is the hero's spell bar again; a
    /// character without one starts with its creature's spells (2067) as their installed spell
    /// items (2018, the book page's item of each spell), so the quick bar's hero column (pages
    /// 11..=15) shows them. The character-sheet sync's combat arts follow (0x00630340 ->
    /// 0x00624630, [`World::hero_ability_spells`]): a hero learns the arts of its **own** ability
    /// slots, which is what the hero rows without 2067 spells cast. [draft: the engine path that
    /// fills a new hero's memory was not found; the summon template carries none (0x00624D70).]
    pub(crate) fn hero_spell_memory(&mut self, player: u16, slot: u8, figure: u16, spells: &[u16]) {
        let character = slot.saturating_add(1);
        if self.has_spell_memory(player, character) {
            // A memory the character already has (a save's, an earlier summon's) is its bar, but a
            // hero's spells are its creature's own pre-determined ones (chunk 2067; the avatar's
            // book has no say, the owner's r67 review): an empty or stale memory is completed with
            // them, in the creature's order, on the lowest free slots (r68).
            let mut memory = self.spell_memory(player, character);
            let mut changed = false;
            for spell in spells.iter().filter(|s| **s != 0) {
                let Some(item) = self.book_item_of_spell(*spell) else {
                    continue;
                };
                if memory.contains(&item) {
                    continue;
                }
                if let Some(free) = memory.iter_mut().find(|held| **held == 0) {
                    *free = item;
                    changed = true;
                }
            }
            if changed {
                self.heroes.memory.insert((player, character), memory);
            }
            self.sync_spell_bar(player, character, figure);
            // A creature spell with no installed book item (chunk 2018 names none) stays on the
            // figure's book only, behind the memory's slots.
            let mut book = self.spellbook(figure).to_vec();
            for spell in spells.iter().filter(|s| **s != 0) {
                if !book.contains(spell) {
                    book.push(*spell);
                }
            }
            self.set_spellbook(figure, book);
        } else {
            let mut memory = [0u16; crate::spellmemory::MEMORY_SLOTS];
            for (cell, spell) in memory.iter_mut().zip(spells) {
                *cell = self.book_item_of_spell(*spell).unwrap_or(0);
            }
            if memory.iter().any(|m| *m != 0) {
                self.heroes.memory.insert((player, character), memory);
            }
        }
        self.hero_ability_spells(player, slot, figure);
    }

    /// The installed spell item (inventory page 9) that stands for `spell` (chunk 2018), the
    /// lowest item id first.
    pub fn book_item_of_spell(&self, spell: u16) -> Option<u16> {
        self.handlers
            .spells
            .item_spells()
            .filter(|(_, s)| *s == spell)
            .map(|(i, _)| i)
            .find(|i| self.page_of_item(*i) == crate::spellmemory::BOOK_PAGE)
    }

    /// The character a figure is (DB slot of `0x7DA`/`0x7DB`): `(player, 0)` for a player's
    /// avatar, `(player, k + 1)` for the hero summoned from place `k`.
    pub fn character_of(&self, figure: u16) -> Option<(u16, u8)> {
        if let Some((player, slot)) = self.hero_slot_of(figure) {
            return Some((player, slot.saturating_add(1)));
        }
        let owner = self.figure(figure).map(|f| f.owner)?;
        (self.avatar_of(owner) == Some(figure)).then_some((owner, 0))
    }

    /// Put the backpack item `item` on `figure`'s equipment slot `at` (the inventory window's
    /// drop on a character, the equip command 0x0062AB90): the item leaves the owner's backpack,
    /// whatever the slot held goes back into it, and the character's worn set (DB `0x7DA`, what
    /// a re-summoned hero wears, HERO-01-11) follows the figure. Returns the item taken off (0
    /// for none).
    ///
    /// The engine's equip command runs the equip check (ITEM-01-5) for the six worn slots and
    /// refuses the move when it fails (the answer 0x1F4D carries reason 13, and the item stays
    /// where it was; there is no penalty). It also refuses with reason 8 when the item taken off
    /// finds no free slot on its page (the 0xFFF test at 0x0062AD00). Without the item tables no
    /// check can run and the move is allowed.
    pub fn equip_character(
        &mut self,
        figure: u16,
        at: u8,
        item: u16,
    ) -> Result<Option<u16>, EquipError> {
        let (owner, character) = self.character_of(figure).ok_or(EquipError::Invalid)?;
        if let Some(catalog) = self.loot.catalog.as_ref() {
            // The destination slot's own rule first (0x0062AB90), then the equip check.
            if !catalog.items.equip_slot_accepts(item, at) {
                return Err(EquipError::Slot);
            }
            let level = self.figure(figure).map_or(1, |f| f.level);
            // A summoned hero answers the check with its own record's abilities (the same
            // table the window's red tile reads), the avatar with the owner's.
            let slots = self
                .hero_record_of(figure)
                .map(|r| &r.abilities[..])
                .or_else(|| self.xp.abilities(owner))
                .unwrap_or(&[]);
            if !catalog.items.requirements_met(item, level, slots) {
                return Err(EquipError::Requirements);
            }
        }
        let units = self.units.clone().ok_or(EquipError::Invalid)?;
        let back = self
            .figure(figure)
            .and_then(|f| f.equipment.get(usize::from(at)).copied())
            .unwrap_or(0);
        let mut inv = self.loot.inventory(owner).cloned().unwrap_or_default();
        let entry = inv
            .entries
            .iter()
            .position(|e| e.item == item)
            .ok_or(EquipError::Invalid)?;
        if back != 0 {
            let page = self.page_of_item(back);
            if inv.put(back, 1, page, |i| self.page_of_item(i)).is_none() {
                return Err(EquipError::NoRoom);
            }
        }
        // The knock-on move (0x0062AB90): the item the new one excludes goes to the backpack too;
        // no room for it refuses the whole equip.
        let knocked = self.loot.catalog.as_ref().and_then(|c| {
            let worn = self.figure(figure).map(|f| f.equipment)?;
            c.items.equip_knock_on(item, at, &worn)
        });
        if let Some((_, other)) = knocked {
            let page = self.page_of_item(other);
            if inv.put(other, 1, page, |i| self.page_of_item(i)).is_none() {
                return Err(EquipError::NoRoom);
            }
        }
        inv.remove_at(entry);
        let f = self.figure_mut(figure).ok_or(EquipError::Invalid)?;
        if let Some((other_at, _)) = knocked {
            units.unequip(f, other_at);
        }
        let back = units.equip(f, at, item);
        let worn = f.equipment;
        self.loot.set_inventory(owner, inv);
        self.heroes.equipment.insert((owner, character), worn);
        Ok(Some(back))
    }

    /// Take the item off `figure`'s equipment slot `at` into the owner's backpack; the
    /// character's worn set follows. Returns the item (0 when the slot was empty). The move is
    /// refused when the backpack's page cannot take the item (the free-slot allocator answers
    /// 0xFFF, 0x00646210; draft: the engine's unequip path shows no explicit check).
    pub fn unequip_character(&mut self, figure: u16, at: u8) -> Result<Option<u16>, EquipError> {
        let (owner, character) = self.character_of(figure).ok_or(EquipError::Invalid)?;
        let units = self.units.clone().ok_or(EquipError::Invalid)?;
        let back = self
            .figure(figure)
            .and_then(|f| f.equipment.get(usize::from(at)).copied())
            .unwrap_or(0);
        let mut inv = self.loot.inventory(owner).cloned().unwrap_or_default();
        if back != 0 {
            let page = self.page_of_item(back);
            if inv.put(back, 1, page, |i| self.page_of_item(i)).is_none() {
                return Err(EquipError::NoRoom);
            }
        }
        let f = self.figure_mut(figure).ok_or(EquipError::Invalid)?;
        let back = units.unequip(f, at);
        let worn = f.equipment;
        self.loot.set_inventory(owner, inv);
        self.heroes.equipment.insert((owner, character), worn);
        Ok(Some(back))
    }

    /// Put the backpack item `item` into the **waiting** hero of board place `place`'s worn set
    /// (the inventory's drop on a board hero that is not summoned: the equip command
    /// 0x0062AB90 with the character `place + 1` works on the DB `0x7DA` store, no figure): the
    /// item leaves the owner's backpack, the slot's previous item goes back into it, and the
    /// summon dresses the figure from the store (`hero_figure`, HERO-01-11). The equip check
    /// (ITEM-01-5) reads the hero record's own level and abilities.
    pub fn equip_waiting_hero(
        &mut self,
        owner: u16,
        place: u8,
        at: u8,
        item: u16,
    ) -> Result<Option<u16>, EquipError> {
        let character = u8::try_from(u16::from(place) + 1).map_err(|_| EquipError::Invalid)?;
        self.waiting_hero_record(owner, place)
            .ok_or(EquipError::Invalid)?;
        let record = self
            .heroes
            .records
            .get(&(owner, place))
            .cloned()
            .ok_or(EquipError::Invalid)?;
        if let Some(catalog) = self.loot.catalog.as_ref() {
            if !catalog.items.equip_slot_accepts(item, at) {
                return Err(EquipError::Slot);
            }
            if !catalog
                .items
                .requirements_met(item, record.level.max(1), &record.abilities)
            {
                return Err(EquipError::Requirements);
            }
        }
        // The equip command's own guard: the move runs on the unit tables (the check above
        // already read them through the item rules).
        self.units.as_ref().ok_or(EquipError::Invalid)?;
        let mut worn = self
            .heroes
            .equipment
            .get(&(owner, character))
            .copied()
            .unwrap_or([0; 16]);
        let back = worn.get(usize::from(at)).copied().unwrap_or(0);
        let mut inv = self.loot.inventory(owner).cloned().unwrap_or_default();
        let entry = inv
            .entries
            .iter()
            .position(|e| e.item == item)
            .ok_or(EquipError::Invalid)?;
        if back != 0 {
            let page = self.page_of_item(back);
            if inv.put(back, 1, page, |i| self.page_of_item(i)).is_none() {
                return Err(EquipError::NoRoom);
            }
        }
        // The knock-on move (0x0062AB90): the item the new one excludes goes to the backpack too.
        let knocked = self
            .loot
            .catalog
            .as_ref()
            .and_then(|c| c.items.equip_knock_on(item, at, &worn));
        if let Some((other_at, other)) = knocked {
            let page = self.page_of_item(other);
            if inv.put(other, 1, page, |i| self.page_of_item(i)).is_none() {
                return Err(EquipError::NoRoom);
            }
            if let Some(slot) = worn.get_mut(usize::from(other_at)) {
                *slot = 0;
            }
        }
        inv.remove_at(entry);
        if let Some(slot) = worn.get_mut(usize::from(at)) {
            *slot = item;
        }
        self.loot.set_inventory(owner, inv);
        self.heroes.equipment.insert((owner, character), worn);
        Ok(Some(back))
    }

    /// Take the item on the waiting hero of board place `place`'s worn slot `at` off into the
    /// owner's backpack (the reverse of [`World::equip_waiting_hero`]). Returns the item (0
    /// when the slot was empty).
    pub fn unequip_waiting_hero(
        &mut self,
        owner: u16,
        place: u8,
        at: u8,
    ) -> Result<Option<u16>, EquipError> {
        let character = u8::try_from(u16::from(place) + 1).map_err(|_| EquipError::Invalid)?;
        let mut worn = self
            .heroes
            .equipment
            .get(&(owner, character))
            .copied()
            .unwrap_or([0; 16]);
        let back = worn.get(usize::from(at)).copied().unwrap_or(0);
        if back == 0 {
            return Ok(None);
        }
        let mut inv = self.loot.inventory(owner).cloned().unwrap_or_default();
        let page = self.page_of_item(back);
        if inv.put(back, 1, page, |i| self.page_of_item(i)).is_none() {
            return Err(EquipError::NoRoom);
        }
        if let Some(slot) = worn.get_mut(usize::from(at)) {
            *slot = 0;
        }
        self.loot.set_inventory(owner, inv);
        self.heroes.equipment.insert((owner, character), worn);
        Ok(Some(back))
    }

    /// The slot's hero record, made from its board item when the world has none yet.
    fn hero_record_for_slot(&mut self, player: u16, slot: u8) -> Result<HeroRecord, SummonError> {
        if let Some(r) = self.heroes.records.get(&(player, slot)) {
            return Ok(r.clone());
        }
        let item = self
            .heroes
            .board(player)
            .heroes
            .get(usize::from(slot))
            .copied()
            .unwrap_or(0);
        let record = self
            .heroes
            .catalog
            .as_ref()
            .and_then(|c| c.record_for(item))
            .ok_or(SummonError::NoRune)?;
        self.heroes.records.insert((player, slot), record.clone());
        Ok(record)
    }

    /// The waiting hero of board place `place`'s record, made from its board item when the
    /// world has none yet: the paperdoll's owner - what the character window shows and what
    /// the equip command's check reads (the summon re-reads the same record).
    pub fn waiting_hero_record(&mut self, player: u16, place: u8) -> Option<&HeroRecord> {
        if !self.heroes.records.contains_key(&(player, place)) {
            let record = self.hero_record_for_slot(player, place).ok()?;
            self.heroes.records.insert((player, place), record);
        }
        self.heroes.records.get(&(player, place))
    }

    /// The figure a hero record makes (0x006BA390 -> 0x0070002E with kind 9): the record's
    /// level and base words, armour base 0 (a hero is no civilian, FIG-STAT-06), the
    /// character's worn items (FIG-STAT-07), Life and Mana derived as for a hero (FIG-STAT-04)
    /// and the weapon blocks of its weapons, not scaled (as the avatar's, FIG-STAT-T3).
    pub fn hero_figure(&self, player: u16, slot: u8, record: &HeroRecord) -> Figure {
        let race = self
            .heroes
            .catalog
            .as_ref()
            .and_then(|c| c.creature(record.creo))
            .map_or(0, |c| c.race);
        // The creation copies the creature row's head (record +180) and its `Flags` bit 0 into the
        // figure's FEMALE flag (0x006F6082 / 0x0070002E family, the same routine a unit figure
        // goes through; FIG-STAT-437/-462, HERO-01-06). Without them a female hero was drawn with
        // the male meshes and its face came from the renderer's unit lookup, which has no unit.
        let head = self
            .heroes
            .catalog
            .as_ref()
            .and_then(|c| c.creature(record.creo))
            .map_or(u16::from(record.head), |c| c.head);
        let mut flags = 0;
        if record.female() {
            flags |= crate::figure::figure_flags::FEMALE;
        }
        let mut f = Figure {
            race,
            level: record.level.max(1),
            owner: player,
            unit_id: 0,
            head,
            flags,
            // The record carries the creature row's `Scaling` at +0x71; the creation routine
            // stores it in the figure record at +0x205 (FIG-STAT-T4 rule 6).
            scale: record.scaling,
            ..Figure::default()
        };
        for (id, word) in RECORD_STATS.iter().zip(record.stats) {
            f.stats.get_mut(*id).base = word;
        }
        f.job.task = KIND_HERO;
        let worn = self
            .heroes
            .equipment
            .get(&(player, slot + 1))
            .copied()
            .unwrap_or_default();
        if let Some(units) = &self.units {
            for (at, item) in worn.iter().enumerate() {
                if *item != 0 {
                    units.wear(&mut f, at as u8, *item);
                }
            }
            // A hero that comes back wearing a whole set has the set's effect at once (ITEM-01-6).
            units.refresh_set_bonus(&mut f);
            units.derive_life_mana(&mut f, true);
            units.arm(&mut f, false);
        } else {
            f.equipment = worn;
        }
        if f.melee == crate::figure::Weapon::default() {
            f.melee = BARE_HANDS;
        }
        f
    }

    /// Clear the hero slots whose hero has died or is gone (0x006FF4DA, run by the death
    /// clean-up 0x006FF7E3: a figure of kind 9 leaves its player's hero slot). The rune stays on
    /// the board, so the hero can be summoned again at once; nothing is given back.
    pub(crate) fn hero_pass(&mut self) {
        let gone: Vec<((u16, u8), u16)> = self
            .heroes
            .summoned
            .iter()
            .filter(|(_, &fig)| {
                self.figure(fig).is_none_or(|f| {
                    f.is_free() || f.has_flag(figure_flags::DEAD) || f.job.task != KIND_HERO
                })
            })
            .map(|(k, f)| (*k, *f))
            .collect();
        for ((player, slot), figure) in gone {
            self.heroes.summoned.remove(&(player, slot));
            self.heroes.events.push(HeroEvent::Died {
                player,
                slot,
                figure,
            });
        }
    }

    /// The summoning of a hero starts at the monument (0x006BEC60 for a kind-9 figure): the
    /// effect `kGdEffectSummonHero` runs on the monument for the summoning time, and the rune
    /// power loses [`SUMMON_POWER`].
    pub(crate) fn hero_summoning_started(&mut self, player: u16, at: Cell, ticks: u16) {
        self.add_visual_effect(
            effect_kind::SUMMON_HERO,
            0,
            EffectAt::Cell(at),
            EffectAt::Cell(at),
            u32::from(ticks),
        );
        let e = self.rts.power.entry(player).or_insert((
            crate::rts::monument::POWER_MAX,
            crate::rts::monument::POWER_MAX,
        ));
        e.0 = e.0.saturating_sub(SUMMON_POWER);
    }

    /// The hero comes out of the monument (0x006BEC60): `kGdEffectHeroAppears` on the figure for
    /// [`APPEAR_TICKS`].
    pub(crate) fn hero_appeared(&mut self, player: u16, slot: u8, figure: u16, at: Cell) {
        self.add_visual_effect(
            effect_kind::HERO_APPEARS,
            0,
            EffectAt::Cell(at),
            EffectAt::Figure(figure),
            APPEAR_TICKS,
        );
        self.heroes.events.push(HeroEvent::Appeared {
            player,
            slot,
            figure,
        });
    }

    /// A queued hero's summoning is cancelled (0x006BA1E0): the figure goes, the player's hero
    /// slot is cleared, and a summoning in progress gives its [`SUMMON_POWER`] back.
    pub(crate) fn hero_cancelled(&mut self, player: u16, slot: u8, in_progress: bool) {
        self.heroes.summoned.remove(&(player, slot));
        if in_progress {
            let e = self.rts.power.entry(player).or_insert((
                crate::rts::monument::POWER_MAX,
                crate::rts::monument::POWER_MAX,
            ));
            e.0 = (e.0 + SUMMON_POWER).min(e.1);
        }
    }
}

impl World {
    /// The avatar's own equip (the inventory window's wear on the character the window shows
    /// when it is no recorded character: the take-out, the wear through the unit catalogue,
    /// and the displaced item back into the backpack, in one rule). `index` names the
    /// backpack entry; the apply refuses when the entry or the catalogue is gone (the UI
    /// queued it against the world it read, MP-01-17).
    pub fn equip_avatar_item(&mut self, owner: u16, hero: u16, index: usize, slot: u8) -> bool {
        let Some(mut inv) = self.loot.inventory(owner).cloned() else {
            return false;
        };
        let Some(catalog) = self.loot.catalog.clone() else {
            return false;
        };
        let Some(units) = self.units.clone() else {
            return false;
        };
        let Some(entry) = inv.entries.get(index).copied() else {
            return false;
        };
        inv.remove_at(index);
        let mut back = 0;
        if let Some(f) = self.figure_mut(hero) {
            back = units.equip(f, slot, entry.item);
        }
        if back != 0 {
            let page_of = |item: u16| catalog.item(item).map_or(0, |row| row.page());
            let page = page_of(back);
            inv.put(back, 1, page, page_of);
        }
        self.loot.set_inventory(owner, inv);
        true
    }

    /// The avatar's own unequip: the worn item comes off into the backpack (the unit
    /// catalogue's rule), in one command.
    pub fn unequip_avatar_item(&mut self, owner: u16, hero: u16, slot: u8) -> bool {
        let Some(mut inv) = self.loot.inventory(owner).cloned() else {
            return false;
        };
        let Some(catalog) = self.loot.catalog.clone() else {
            return false;
        };
        let Some(units) = self.units.clone() else {
            return false;
        };
        let mut back = 0;
        if let Some(f) = self.figure_mut(hero) {
            back = units.unequip(f, slot);
        }
        if back != 0 {
            let page_of = |item: u16| catalog.item(item).map_or(0, |row| row.page());
            let page = page_of(back);
            inv.put(back, 1, page, page_of);
        }
        self.loot.set_inventory(owner, inv);
        true
    }

    /// The first rune-board place `item` fits (HERO-01-01): a hero rune on the first open
    /// empty hero place, a worker rune on its race's place (a mod race's own numbering takes the
    /// first free worker place, [`HeroState::worker_place`]). The inventory window's click
    /// queues `PlaceRune` with no slot and the apply takes this one, so every peer computes
    /// the same place from the same world (MP-01-17).
    pub fn first_rune_place(&self, owner: u16, item: u16) -> Option<BoardSlot> {
        let rune = self.heroes.catalog.as_ref()?.item(item)?;
        if rune.is_hero() {
            let board = self.heroes.board(owner);
            let open = self.open_hero_slots_of(owner);
            (0..open)
                .find(|i| board.heroes.get(*i) == Some(&0))
                .or((open > 0).then_some(0))
                .and_then(|i| u8::try_from(i).ok())
                .map(BoardSlot::Hero)
        } else {
            self.heroes
                .worker_place(owner, rune.race)
                .and_then(|i| u8::try_from(i).ok())
                .map(BoardSlot::Worker)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hero_slots_open_with_the_avatars_level() {
        let open: Vec<usize> = [0u8, 1, 4, 5, 7, 8, 10, 11, 15, 16, 50]
            .iter()
            .map(|l| open_hero_slots(*l))
            .collect();
        assert_eq!(open, vec![0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5]);
    }

    #[test]
    fn only_an_empty_place_greys_the_summon_button() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        w.heroes.boards.insert(
            1,
            RuneBoard {
                heroes: [781, 0, 0, 0, 0],
                workers: [0; WORKER_SLOTS],
            },
        );
        assert!(
            w.can_summon_hero(1, 0),
            "a rune on the place offers its hero"
        );
        assert!(!w.can_summon_hero(1, 1), "an empty place is grey");
        assert!(!w.can_summon_hero(1, HERO_SLOTS as u8), "past the board");
    }

    /// SPELL-01-26 (r65): the character-sheet sync (0x00630340) serves a **hero** from the
    /// character's own ability slots — not the avatar's — and the auto-learn 0x00624630 turns
    /// every reached level of a combat school into its item, installed at the character's lowest
    /// free book slot. Ours keeps a hero's book as its character's memory, so the items land
    /// there: light 1 and 2 are 3211/3212 and heavy 1 is 3207 (the table), the magic school 7
    /// has no entry, and a second pass adds nothing.
    #[test]
    fn a_heros_own_ability_slots_install_their_combat_arts() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        let mut abilities = [[0xFF; 3]; ABILITY_SLOTS];
        abilities[0] = [1, 0, 2];
        abilities[1] = [2, 0, 1];
        abilities[2] = [7, 0, 3];
        w.heroes.records.insert(
            (1, 0),
            HeroRecord {
                abilities,
                ..HeroRecord::default()
            },
        );
        let added = w.hero_ability_spells(1, 0, 7);
        assert_eq!(added, vec![3211, 3212, 3207], "light 1, light 2, heavy 1");
        assert_eq!(&w.spell_memory(1, 1)[..3], &[3211, 3212, 3207]);
        assert!(
            w.spell_memory(1, 1)[3..].iter().all(|m| *m == 0),
            "the arts fill the lowest free slots"
        );
        assert!(
            w.hero_ability_spells(1, 0, 7).is_empty(),
            "a second pass finds the arts in the book"
        );
        // A character with a memory of its own keeps it; the arts take the free slots after it.
        let mut memory = [0u16; crate::spellmemory::MEMORY_SLOTS];
        memory[0] = 3215;
        w.set_spell_memory(1, 1, None, memory);
        let added = w.hero_ability_spells(1, 0, 7);
        assert_eq!(added, vec![3211, 3212, 3207]);
        assert_eq!(
            &w.spell_memory(1, 1)[..4],
            &[3215, 3211, 3212, 3207],
            "the memorised art stays first"
        );
        // No record, no pass.
        assert!(w.hero_ability_spells(1, 3, 9).is_empty());
    }

    /// A board whose orc, troll and dark elf runes stand under each other's page (an older
    /// OpenForce save) is sorted by the runes' races; a right board stays, and a rune of a mod
    /// race keeps its place or takes a free one.
    #[test]
    fn worker_runes_settle_in_their_races_places() {
        let mut catalog = HeroCatalog::default();
        // The item id is 100 + the rune race; 107 is a mod race's rune.
        for race in 1..=7u8 {
            let id = 100 + u16::from(race);
            catalog.items.insert(
                id,
                RuneItem {
                    id,
                    kind: item_type::BOARD,
                    race,
                    ..RuneItem::default()
                },
            );
        }
        let settle = |workers: [u16; WORKER_SLOTS]| {
            let mut board = RuneBoard {
                heroes: [781, 0, 0, 0, 0],
                workers,
            };
            board.settle_workers(&catalog);
            assert_eq!(board.heroes, [781, 0, 0, 0, 0]);
            board.workers
        };
        let right = [101, 103, 102, 104, 105, 106];
        assert_eq!(settle(right), right);
        assert_eq!(settle([101, 103, 102, 106, 104, 105]), right);
        assert_eq!(settle([101, 0, 0, 0, 104, 0]), [101, 0, 0, 104, 0, 0]);
        // The mod race's rune stays where it lies; displaced by the orc's, it takes a free place.
        assert_eq!(settle([101, 107, 0, 0, 0, 0]), [101, 107, 0, 0, 0, 0]);
        assert_eq!(settle([101, 0, 0, 107, 104, 0]), [101, 107, 0, 104, 0, 0]);
    }

    #[test]
    fn worker_slots_follow_the_board_order() {
        // human, dwarf, elf, orc, troll, dark elf
        let slots: Vec<Option<usize>> = (1..=6).map(worker_slot_of_rune_race).collect();
        assert_eq!(
            slots,
            vec![Some(0), Some(2), Some(1), Some(3), Some(4), Some(5)]
        );
        // engine races 1 human, 2 dwarf, 3 elf, 4 troll, 5 orc, 6 dark elf
        let runes: Vec<Option<u8>> = (1..=6).map(rune_race_of).collect();
        assert_eq!(
            runes,
            vec![Some(1), Some(3), Some(2), Some(5), Some(4), Some(6)]
        );
        // The engine knows exactly these six rune races: a mod race's own numbering (7 and up)
        // has no place of its own (`HeroState::worker_place` gives it a free one).
        assert_eq!(worker_slot_of_rune_race(7), None);
        assert_eq!(worker_slot_of_rune_race(0), None);
    }

    /// A board item of each rune race the tests use: 796 the human worker (race 1), 9001 a mod
    /// race's rune of rune race 7, 9002 one of rune race 8.
    fn board_catalog() -> HeroCatalog {
        let mut c = HeroCatalog::default();
        for (id, race) in [
            (796u16, 1u8),
            (797, 2),
            (798, 3),
            (799, 4),
            (800, 5),
            (801, 6),
            (9001, 7),
            (9002, 8),
        ] {
            c.items.insert(
                id,
                RuneItem {
                    id,
                    kind: item_type::BOARD,
                    race,
                    creo: 0,
                    name: String::new(),
                },
            );
        }
        c
    }

    fn board_world(workers: [u16; WORKER_SLOTS]) -> World {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        w.heroes.catalog = Some(Arc::new(board_catalog()));
        w.heroes.boards.insert(
            1,
            RuneBoard {
                heroes: [0; HERO_SLOTS],
                workers,
            },
        );
        w
    }

    /// RACE-NEW 33 / AI-PLAN D11: the six shipped rune races keep the engine's place; a race the
    /// engine's six places do not know (a mod race's `RuneRace` above 6) takes the place that
    /// already holds its rune, else the first free one, so its rune can be put on the board at
    /// all. A full board has no place for it.
    #[test]
    fn a_mod_rune_race_takes_a_free_worker_place() {
        // The six shipped worker runes fill every place: nothing is free for race 7's rune.
        let mut w = board_world([796, 797, 798, 799, 800, 801]);
        assert_eq!(w.heroes.worker_place(1, 7), None);
        assert!(!w.heroes.worker_place_fits(1, 7, 0));
        // The human rune keeps its own place even when occupied (a drop swaps the old item back
        // to the rune page, HERO-01-01).
        assert_eq!(w.heroes.worker_place(1, 1), Some(0));
        assert!(w.heroes.worker_place_fits(1, 1, 0));
        assert!(!w.heroes.worker_place_fits(1, 1, 1));
        // A free place takes the mod rune, and only that place.
        w.heroes.boards.insert(
            1,
            RuneBoard {
                heroes: [0; HERO_SLOTS],
                workers: [796, 797, 0, 799, 800, 801],
            },
        );
        assert_eq!(w.heroes.worker_place(1, 7), Some(2));
        assert!(w.heroes.worker_place_fits(1, 7, 2));
        assert!(!w.heroes.worker_place_fits(1, 7, 3));
        // A place that already holds the race's rune stays its place, ahead of an earlier free
        // one (a second rune of the same race replaces it).
        w.heroes.boards.insert(
            1,
            RuneBoard {
                heroes: [0; HERO_SLOTS],
                workers: [796, 0, 0, 9001, 800, 801],
            },
        );
        assert_eq!(w.heroes.worker_place(1, 7), Some(3));
    }

    /// The board answers with the item of the rune race it is asked for: the race-to-rune
    /// resolution is the world's (`World::rune_race`), the board's own lookup is the item race.
    #[test]
    fn the_board_answers_with_the_rune_race_it_is_asked_for() {
        let w = board_world([0, 796, 0, 9001, 0, 9002]);
        assert_eq!(w.heroes.worker_item(1, 1), Some(796));
        assert_eq!(w.heroes.worker_item(1, 7), Some(9001));
        assert_eq!(w.heroes.worker_item(1, 8), Some(9002));
        assert_eq!(w.heroes.worker_item(1, 2), None, "no rune of that race");
        assert_eq!(w.heroes.worker_item(2, 1), None, "no board for that player");
        // A hero rune (race 0) takes no worker place, even on an empty board.
        assert_eq!(w.heroes.worker_place(1, 0), None);
        assert!(!w.heroes.worker_place_fits(1, 0, 0));
    }

    /// The race -> rune-race resolution a world does: the race table's row when it has one (a
    /// copied faction's own numbering, RACE-NEW 33), the engine's numbering otherwise.
    #[test]
    fn a_race_rows_rune_race_reaches_the_worker_item() {
        let mut w = board_world([0, 796, 0, 0, 0, 9002]);
        assert_eq!(w.rune_race(1), Some(1));
        assert_eq!(w.worker_item(1, 1), Some(796));
        // A race 9 row that plays the human tables (EngineRace 1) but keeps worker runes of its
        // own numbering 8: the board's rune 8 item is its worker item, not the human one.
        let mut catalog = crate::rts::catalog::RtsCatalog::default();
        catalog.race_defs.insert(
            9,
            crate::rts::catalog::RaceDef {
                race: 9,
                headquarters: (201, 202, 203),
                monument: 0x400,
                rune_race: 8,
                engine_race: 1,
            },
        );
        w.rts.catalog = Some(Arc::new(catalog));
        assert_eq!(w.rune_race(9), Some(8));
        assert_eq!(w.worker_item(1, 9), Some(9002));
        assert_eq!(
            w.rune_race(7),
            None,
            "no row and not one of the engine's six"
        );
    }
}
