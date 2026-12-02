// SPDX-License-Identifier: GPL-3.0-or-later
//! Importing an avatar of the original game (SAVE-01-17/18, SAVE-01-I1).
//!
//! The original keeps a hero twice: in every character save (`save\CHAR\<Hero>~<Label>.sav`: the
//! 212-byte hero block and the carried item list) and, inside a map save, in the player
//! database (the same block in its 210-byte form plus the bag page). Starting the add-on with an
//! imported hero must give the player *that* hero: the sheet, the school, the experience, the
//! purse, what is worn and what is carried - not a fresh level-1 hero with the same name.
//!
//! What the import carries:
//! - name, level, the seven attributes, school and specialisation (`AvatarChoice`);
//! - the four resistances and three speeds (block words 7..14);
//! - the ten ability slots, experience, free stat and ability points ([`HeroProgress`]);
//! - copper, silver and gold as one purse;
//! - the worn items (item-list kind 2, the position is the equipment slot);
//! - the carried items of every page the world keeps (kind 1 bag, 8/9 spell pages, the rune page
//!   0x10), and the memorised spell bar (kind 10) and the spell book (kind 9).
//!
//! The head comes with the block (`+0x9F`, the word the figure record carries at `+180`); the
//! sex does not - no block byte carries it, and only the avatar figure's creation flag 0x800 does
//! (FIG-STAT-07), so an import from a character save alone starts as the male figure.
//!
//! What it does not carry (the format does not hold it, or holds it unread): the sex (see above),
//! the companions' equipment (kinds 3..6), the rune board (kinds 0x11..0x18) and the plan board
//! (kinds 0x19..0x26, [`KIND_LIMIT`]), which belong to the campaign progress of the old game.

use std::path::{Path, PathBuf};

use sf_game::avatar::{Archetype, AvatarChoice};
use sf_game::experience::HeroProgress;
use sf_game::loot::{Inventory, InventoryEntry};
use sf_game::stats::AttributeId;
use sf_game::World;
use sf_save::charsave::{Hero, RawRecord};

/// The item-list kind of the avatar's worn items (the position is the equipment slot).
const KIND_WORN: u8 = 2;
/// The item-list kind of the memorised spell scrolls (the spell bar).
const KIND_MEMORY: u8 = 10;
/// The item-list kind of the spell book.
const KIND_SPELLBOOK: u8 = 9;
/// The highest item-list kind the import takes: the engine's import handler reads the record's
/// `kind` byte in `1..=0x14` (SAVE-01-18, 0x00628A20). Above it lie the plan board's pages
/// (`0x19` the scrolls, `0x1A..0x1F` the building plans, `0x20..0x26` the unit plans,
/// `rts::plans`), which belong to the old game's campaign progress: an imported hero takes no
/// board (PLAY-01-07/-10 - start mode 3 applies no "Presetting Inventory").
const KIND_LIMIT: u8 = 0x14;

/// An avatar read from the original game's files.
#[derive(Clone, Debug)]
pub struct ImportedAvatar {
    /// Name, level, attributes, school and specialisation.
    pub choice: AvatarChoice,
    /// The 14 base words (attributes in block order, resistances, speeds).
    pub base_words: [u16; 14],
    /// Level, experience and the free points.
    pub progress: HeroProgress,
    /// The ten ability slots.
    pub abilities: Vec<[u8; 3]>,
    /// The purse in copper.
    pub copper: u32,
    /// Worn items as `(equipment slot, item id)`.
    pub worn: Vec<(u8, u16)>,
    /// The carried items, pages as the original keeps them.
    pub bag: Inventory,
    /// The spell scrolls of the memorised spell bar, in order.
    pub memory: Vec<u16>,
    /// The scrolls of the spell book.
    pub spellbook: Vec<u16>,
    /// The file the avatar was read from.
    pub source: PathBuf,
}

impl ImportedAvatar {
    /// A one-line account of what was imported, for the log.
    pub fn summary(&self) -> String {
        format!(
            "{} (level {}, xp {}, school {}, {} worn, {} carried, {} spells bar/{} book, {} copper) from {}",
            self.choice.name,
            self.progress.level,
            self.progress.xp,
            self.choice.archetype.school(),
            self.worn.len(),
            self.bag.entries.len(),
            self.memory.len(),
            self.spellbook.len(),
            self.copper,
            self.source.display()
        )
    }
}

/// Build the import from a hero block and its item list.
pub fn from_hero(hero: &Hero, items: &[RawRecord], source: &Path) -> ImportedAvatar {
    // Attributes in the block's order: agility, charisma, dexterity, intelligence, stamina,
    // strength, wisdom - the order of `Stat::ALL`.
    let mut stats = [0u16; 7];
    for (slot, word) in stats.iter_mut().zip(hero.base_stats) {
        *slot = word;
    }
    let first = hero.ability_slots.first().copied().unwrap_or([0xFF; 3]);
    let school = (first[0] != 0xFF).then_some(first[0]);
    let spec = hero
        .ability_slots
        .get(1)
        .filter(|s| s[0] == first[0])
        .map_or(first[1], |s| s[1]);
    let mut choice = AvatarChoice {
        name: hero.name.clone(),
        level: hero.level.max(1),
        stats,
        // The face: the hero block's `+0x9F` head word, which the engine's figure creation copies
        // into the avatar record (`+180`). The sex is not in the block; the avatar figure's
        // creation flag carries it (FIG-STAT-07) where a map save supplies the figure. No
        // `.max(1)`: head 0 means the block carried none (chunk 2049's ids are 1..32; r64).
        head: hero.head,
        ..AvatarChoice::default()
    };
    if let Some(archetype) = school.and_then(Archetype::from_school) {
        choice.set_archetype(archetype);
        if (1..=archetype.specs()).contains(&spec) {
            choice.spec = spec;
        }
    }
    let mut worn = Vec::new();
    let mut bag = Inventory::default();
    let mut memory = Vec::new();
    let mut spellbook = Vec::new();
    for record in items {
        let Some(item) = record.item_id() else {
            continue;
        };
        let kind = record.bytes.first().copied().unwrap_or(0);
        if kind > KIND_LIMIT {
            continue;
        }
        let position = record.lane(1).unwrap_or(0);
        let count = record.lane(3).filter(|c| *c != 0).unwrap_or(1);
        match kind {
            KIND_WORN => {
                if let Ok(slot) = u8::try_from(position) {
                    worn.push((slot, item));
                }
            }
            KIND_MEMORY => memory.push(item),
            _ => {
                if sf_gamesave::lootsave::PAGES.iter().any(|t| t.page == kind) {
                    let taken = bag
                        .entries
                        .iter()
                        .any(|e| e.page == kind && e.slot == position);
                    if !taken && position < sf_game::loot::page_capacity(kind) {
                        bag.entries.push(InventoryEntry {
                            slot: position,
                            item,
                            count,
                            page: kind,
                        });
                    }
                    if kind == KIND_SPELLBOOK {
                        spellbook.push(item);
                    }
                }
            }
        }
    }
    ImportedAvatar {
        choice,
        base_words: hero.base_stats,
        progress: HeroProgress {
            level: hero.level.max(1),
            xp: hero.xp,
            stat_points: u16::from(hero.stat_points),
            ability_points: u16::from(hero.ability_points),
        },
        abilities: hero.ability_slots.to_vec(),
        copper: hero
            .gold
            .saturating_mul(10_000)
            .saturating_add(hero.silver.saturating_mul(100))
            .saturating_add(hero.copper),
        worn,
        bag,
        memory,
        spellbook,
        source: source.to_path_buf(),
    }
}

/// The avatar a character save's **bytes** carry: the hero block and its item list, read in
/// memory. `None` when the bytes are not a character save (a map save, a damaged file, or a blob
/// a peer sent that is not one).
///
/// The lobby's hero card carries the character save byte for byte (`sf_net::hero::HeroCard::save`,
/// `shell/lobby.rs::hero_blob`), so a peer reads the same avatar from the card's blob that a solo
/// import reads from the file (NET-04, FREEGAME-01-03). `source` names the blob in the log.
pub fn from_bytes(bytes: &[u8], source: &Path) -> Option<ImportedAvatar> {
    let file = sf_save::SaveFile::parse(bytes).ok()?;
    let char_save = file.char_save()?;
    Some(from_hero(&char_save.hero, &char_save.items, source))
}

/// The avatar one character save carries: the hero block and its item list. `None` when the file
/// is not a character save (a map save or a damaged file).
///
/// The engine's free game picks a row of its pre-load list and applies *that* file (PLAY-01-03
/// code 7 -> start mode 3): every `save\char\<hero>~<label>.sav` is one state of the hero ("the
/// hero as he left each multiplayer map", FREEGAME-01-03), so the picked file is the hero, not a
/// name looked up again.
pub fn from_file(path: &Path) -> Option<ImportedAvatar> {
    from_bytes(&std::fs::read(path).ok()?, path)
}

/// The avatar one **savegame** carries: a character save's hero block, else the map save's player
/// database (the block of that moment and its bag page).
///
/// The add-on's import panel lists the savegames (`0x00A09B70`) and its Accept starts the game
/// from the picked row (`0x00A097B0` copies that row's save into the start record), so the picked
/// file alone decides the hero - never a name looked up again among the folders.
pub fn from_savegame(path: &Path) -> Option<ImportedAvatar> {
    let bytes = std::fs::read(path).ok()?;
    let file = sf_save::SaveFile::parse(&bytes).ok()?;
    if let Some(char_save) = file.char_save() {
        return Some(from_hero(&char_save.hero, &char_save.items, path));
    }
    let db = file.player_db()?;
    let hero = db.player_main.as_ref()?;
    from_database(&file, hero, &db, path)
}

/// A map save's player database as an avatar: its hero block and the pages of the database the
/// engine's import reads from the **picked savegame** (`0x0058A140`: the inner `DB.sav` of the
/// save, then `0x7D9` the spell book, `0x7DA` slots 0..5 the worn items, `0x7DB` the spell
/// memory and `0x7E3` 1..7 the rune board). `None` for the empty block a database without a
/// player carries.
fn from_database(
    save: &sf_save::SaveFile,
    hero: &Hero,
    db: &sf_save::playerdb::PlayerDb,
    path: &Path,
) -> Option<ImportedAvatar> {
    if hero.name.is_empty() || hero.level == 0 {
        return None;
    }
    let mut imported = from_hero(hero, &[], path);
    // The pages of the save's player database. `0x7DA`/`0x7DB` slot 0 is the avatar (slot `k`
    // is the hero of hero slot `k - 1`, HERO-01-10); a page row is `{player, slot, item, ...}`.
    if let Some(name) = sf_gamesave::lootsave::db_dump_name(save) {
        if let Ok(container) = save.dump(&name) {
            let player = sf_gamesave::dbpages::HUMAN_PLAYER;
            let rows = |chunk: u16, slot: u16| -> Vec<sf_gamesave::lootsave::PageRow> {
                container
                    .chunk(chunk, slot)
                    .and_then(|c| sf_gamesave::lootsave::decode_rows(&c.payload).ok())
                    .map(|rows| {
                        rows.into_iter()
                            .filter(|r| r.player == player && r.item != 0)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            // The worn items of the avatar.
            for row in rows(sf_gamesave::herosave::EQUIP_CHUNK, 0) {
                if let Ok(slot) = u8::try_from(row.slot) {
                    imported.worn.push((slot, row.item));
                }
            }
            // The memorised spell bar, in slot order.
            let mut memory: Vec<(u16, u16)> = rows(sf_gamesave::herosave::MEMORY_CHUNK, 0)
                .into_iter()
                .map(|r| (r.slot, r.item))
                .collect();
            memory.sort_unstable();
            imported.memory = memory.into_iter().map(|(_, item)| item).collect();
            // The item pages the character save takes (bag, spell pages, the rune page).
            for t in sf_gamesave::lootsave::PAGES
                .iter()
                .filter(|t| t.page <= 0x10)
            {
                for row in rows(t.chunk, t.slot) {
                    if row.slot < sf_game::loot::page_capacity(t.page) {
                        imported.bag.entries.push(InventoryEntry {
                            slot: row.slot,
                            item: row.item,
                            count: row.count.max(1),
                            page: t.page,
                        });
                    }
                    if t.page == KIND_SPELLBOOK {
                        imported.spellbook.push(row.item);
                    }
                }
            }
        }
    }
    // A database whose container does not expose the pages: its equip-list records still give
    // the bag (the 11-byte rows the world's own bag reader uses).
    if imported.bag.entries.is_empty() {
        for record in &db.records {
            if let Some(item) = record.item_id() {
                imported.bag.entries.push(InventoryEntry {
                    slot: record.slot(),
                    item,
                    count: 1,
                    page: 1,
                });
            }
        }
    }
    Some(imported)
}

/// Find the avatar `name` in the folders `dirs` (walked recursively, add-on folders included):
/// a character save of that hero wins - the one with the highest level, then the newest - else the
/// player database of the highest-level map save of that player. `None` when nothing names it.
pub fn find(dirs: &[PathBuf], name: &str) -> Option<ImportedAvatar> {
    let mut best: Option<(u8, std::time::SystemTime, ImportedAvatar)> = None;
    let mut fallback: Option<(u8, ImportedAvatar)> = None;
    for dir in dirs {
        let mut stack = vec![dir.clone()];
        while let Some(folder) = stack.pop() {
            let Ok(read) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in read.filter_map(Result::ok) {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
                {
                    continue;
                }
                let prefix = super::player_of_path(&path);
                let Ok(file) = sf_save::SaveFile::load(&path) else {
                    continue;
                };
                if let Some(char_save) = file.char_save() {
                    if !char_save.hero.name.eq_ignore_ascii_case(name)
                        && !prefix.eq_ignore_ascii_case(name)
                    {
                        continue;
                    }
                    let level = char_save.hero.level;
                    let time = entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    if best
                        .as_ref()
                        .is_none_or(|(l, t, _)| (level, time) > (*l, *t))
                    {
                        best = Some((
                            level,
                            time,
                            from_hero(&char_save.hero, &char_save.items, &path),
                        ));
                    }
                } else if prefix.eq_ignore_ascii_case(name) {
                    // A map save: the player database holds the hero block of that moment.
                    let Some(db) = file.player_db() else { continue };
                    let Some(hero) = db.player_main.as_ref() else {
                        continue;
                    };
                    if fallback.as_ref().is_none_or(|(l, _)| hero.level > *l) {
                        if let Some(imported) = from_database(&file, hero, &db, &path) {
                            fallback = Some((hero.level, imported));
                        }
                    }
                }
            }
        }
    }
    best.map(|(_, _, a)| a).or_else(|| fallback.map(|(_, a)| a))
}

/// Put an imported avatar into a new world: the sheet, the worn items, the purse, the bag, the
/// experience, the ability slots and the spell memory. `hero` is the figure `choose_hero` made.
pub fn apply(
    world: &mut World,
    hero: u16,
    units: Option<&sf_game::UnitCatalog>,
    carry: &ImportedAvatar,
) {
    let owner = world
        .figure(hero)
        .map_or(sf_game::avatar::HERO_OWNER, |f| f.owner);
    // The sheet: all 14 base words, then the worn items replace the starter kit's.
    if let Some(figure) = world.figure_mut(hero) {
        let blocks = [
            AttributeId::Agility,
            AttributeId::Charisma,
            AttributeId::Dexterity,
            AttributeId::Intelligence,
            AttributeId::Stamina,
            AttributeId::Strength,
            AttributeId::Wisdom,
            AttributeId::ResistFire,
            AttributeId::ResistIce,
            AttributeId::ResistBlack,
            AttributeId::ResistMind,
            AttributeId::WalkSpeed,
            AttributeId::FightSpeed,
            AttributeId::CastSpeed,
        ];
        for (id, word) in blocks.into_iter().zip(carry.base_words) {
            figure.stats.get_mut(id).base = word;
        }
        figure.level = carry.progress.level.max(1);
        if let Some(units) = units {
            let slots = u8::try_from(figure.equipment.len()).unwrap_or(16);
            for slot in 0..slots {
                let item = carry
                    .worn
                    .iter()
                    .find(|(s, _)| *s == slot)
                    .map_or(0, |(_, i)| *i);
                units.equip(figure, slot, item);
            }
        }
    }
    world.loot.set_copper(owner, carry.copper);
    world.xp.set_hero(owner, carry.progress);
    if !carry.abilities.is_empty() {
        world.xp.set_abilities(owner, carry.abilities.clone());
    }
    if !carry.bag.entries.is_empty() {
        world.loot.set_inventory(owner, carry.bag.clone());
    }
    // The spell book and the bar: known scrolls, then the memorised ones in their places.
    let none = sf_game::items::ItemCatalog::default();
    let rules = units.map_or(&none, |u| u.item_rules());
    for scroll in carry.spellbook.iter().chain(&carry.memory) {
        world.give_spell_item(owner, *scroll, rules);
    }
    // The bar is the save's, empty included: an imported hero is start mode 3, whose start applies
    // no "Presetting Inventory" and teaches no school kit (PLAY-01-07/-10), so the world must not
    // fall back to the school's spells for a save the player carried no scrolls out of.
    let mut memory = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
    for (cell, item) in memory.iter_mut().zip(&carry.memory) {
        *cell = *item;
    }
    world.set_spell_memory(owner, 0, Some(hero), memory);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn block(level: u8, school: u8) -> Hero {
        let mut raw = [0u8; sf_save::charsave::HERO_BLOCK_BYTES];
        raw[4] = level;
        for (i, ch) in "Grargan".encode_utf16().enumerate() {
            raw[5 + i * 2..7 + i * 2].copy_from_slice(&ch.to_le_bytes());
        }
        for (i, v) in [30u16, 31, 32, 33, 34, 35, 36].into_iter().enumerate() {
            raw[0x65 + i * 2..0x67 + i * 2].copy_from_slice(&v.to_le_bytes());
        }
        raw[0x81..0x84].copy_from_slice(&[school, 0, 5]);
        raw[0x84..0x87].copy_from_slice(&[school, 2, 5]);
        raw[0xA1..0xA5].copy_from_slice(&50u32.to_le_bytes());
        raw[0xA5..0xA9].copy_from_slice(&3u32.to_le_bytes());
        raw[0xA9..0xAD].copy_from_slice(&2u32.to_le_bytes());
        raw[0xB9..0xBD].copy_from_slice(&12_345u32.to_le_bytes());
        // The head word (`+0x9F`): the face the engine's figure creation copies into the avatar
        // record (`+180`, SAVE-01-17).
        raw[0x9F..0xA1].copy_from_slice(&9u16.to_le_bytes());
        Hero::from_raw(raw)
    }

    fn record(kind: u8, position: u16, item: u16, count: u16) -> RawRecord {
        let mut bytes = [0u8; 10];
        bytes[0] = kind;
        bytes[2..4].copy_from_slice(&position.to_le_bytes());
        bytes[4..6].copy_from_slice(&item.to_le_bytes());
        bytes[6..8].copy_from_slice(&count.to_le_bytes());
        RawRecord { bytes }
    }

    #[test]
    fn the_hero_block_gives_the_whole_sheet() {
        let hero = block(43, 7);
        let items = [
            record(2, 1, 684, 1),
            record(2, 2, 578, 1),
            record(1, 0, 4432, 1),
            record(1, 3, 3662, 1),
            record(9, 0, 3207, 1),
            record(10, 0, 3207, 1),
            record(1, 1, 0, 0),
            // The plan board's pages (`rts::plans`): kinds above the import handler's 0x14
            // (SAVE-01-18) belong to the old game's campaign progress and are not carried.
            record(0x1A, 3, 280, 1),
            record(0x26, 8, 7239, 1),
        ];
        let got = from_hero(&hero, &items, Path::new("x.sav"));
        assert_eq!(got.choice.name, "Grargan");
        assert_eq!(got.choice.level, 43);
        assert_eq!(got.choice.archetype, Archetype::BlackMage);
        assert_eq!(got.choice.spec, 2);
        assert_eq!(got.choice.head, 9, "the head comes with the block's +0x9F");
        assert_eq!(got.choice.stats[0], 30);
        assert_eq!(got.progress.xp, 12_345);
        assert_eq!(got.copper, 2 * 10_000 + 3 * 100 + 50);
        assert_eq!(got.worn, vec![(1, 684), (2, 578)]);
        // The bag page keeps its two items at their positions; the empty record is dropped.
        let bag: Vec<_> = got
            .bag
            .entries
            .iter()
            .filter(|e| e.page == 1)
            .map(|e| (e.slot, e.item))
            .collect();
        assert_eq!(bag, vec![(0, 4432), (3, 3662)]);
        assert_eq!(got.spellbook, vec![3207]);
        assert_eq!(got.memory, vec![3207]);
        assert!(
            got.bag.entries.iter().all(|e| e.page <= 0x14),
            "the plan board's pages are not carried: {:?}",
            got.bag.entries
        );
    }

    /// The shipped level-43 character save keeps its level, experience, worn items and bag.
    #[test]
    fn a_retail_character_save_imports_whole() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            return;
        };
        let dir = Path::new(&install).join("save").join("CHAR");
        let Some(got) = find(&[dir], "MicRaving") else {
            return;
        };
        assert_eq!(got.choice.name, "MicRaving");
        assert_eq!(got.progress.level, 43, "the highest-level save wins");
        assert_eq!(got.progress.xp, 1_404_262);
        // Slot 0 is the first school (heavy fighter); the black mage school is slot 2.
        assert_eq!(got.choice.archetype, Archetype::HeavyFighter);
        assert_eq!(
            got.abilities.get(2),
            Some(&[7, 0, 18]),
            "every school is kept"
        );
        assert!(got.worn.len() >= 5, "worn: {:?}", got.worn);
        assert!(got.bag.entries.iter().filter(|e| e.page == 1).count() > 200);
        assert!(!got.memory.is_empty() || !got.spellbook.is_empty());
        assert_ne!(got.choice, AvatarChoice::default());
    }

    /// The imported avatar lands in a real world with its sheet, items, purse and spells, not the
    /// school's starter kit and a level-1 sheet.
    #[test]
    fn an_imported_avatar_lands_in_a_world_whole() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            return;
        };
        let save = install
            .join("save")
            .join("campaign3")
            .join("MicRaving~AUTOSAVE.sav");
        let char_dir = install.join("save").join("CHAR");
        if !save.is_file() || !char_dir.is_dir() {
            return;
        }
        let Some(carry) = find(&[char_dir], "MicRaving") else {
            return;
        };
        let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
        let mut world = crate::saves::load_save(&save, &catalogs, std::slice::from_ref(&install))
            .unwrap()
            .world;
        let figure = catalogs
            .new_avatar(&carry.choice, sf_game::Cell::new(10, 10))
            .unwrap();
        let hero = crate::play::choose_hero(&mut world, None, None, Some(figure)).unwrap();
        apply(&mut world, hero, catalogs.units.as_deref(), &carry);
        let figure = world.figure(hero).unwrap();
        assert_eq!(figure.level, 43);
        assert_eq!(world.xp.hero(figure.owner).map(|p| p.xp), Some(1_404_262));
        for (slot, item) in &carry.worn {
            assert_eq!(figure.equipment[usize::from(*slot)], *item, "slot {slot}");
        }
        assert_eq!(
            world.loot.copper(figure.owner),
            carry.copper,
            "the purse is the save's"
        );
        let bag = world.loot.inventory(figure.owner).unwrap();
        assert_eq!(bag.entries.len(), carry.bag.entries.len());
        assert!(world.has_spell_memory(figure.owner, 0));
    }

    #[test]
    fn the_import_is_not_the_generic_default_hero() {
        let got = from_hero(&block(8, 2), &[], Path::new("x.sav"));
        assert_ne!(got.choice, AvatarChoice::default());
        assert_eq!(got.choice.archetype, Archetype::HeavyFighter);
    }
}
