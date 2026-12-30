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
//! - the item list: the worn items of the avatar and of the companions, the item pages, the spell
//!   bar, the rune board and the plan board, as [`ImportItem`] rows that the world's item import
//!   ([`World::import_hero_items`], the engine's `0x1F9F` handler) checks and places.
//!
//! A **savegame** picked on the add-on's import panel gives less than the hero owned there: the
//! engine's reader (0x0058A140, SAVE-01-81) takes the spell book, the worn sets and the rune
//! board, leaves the bag, the scrolls and the carried runes behind, sets the purse to 500 gold,
//! caps the experience, gives a fixed plan board and the start map's quest item.
//!
//! The head comes with the block (`+0x9F`, the word the figure record carries at `+180`); the
//! sex does not - no block byte carries it, and only the avatar figure's creation flag 0x800 does
//! (FIG-STAT-07), so an import from a character save alone starts as the male figure.

use std::path::{Path, PathBuf};

use sf_game::avatar::{Archetype, AvatarChoice};
use sf_game::experience::HeroProgress;
use sf_game::heroimport::{kind, ImportItem};
use sf_game::stats::AttributeId;
use sf_game::World;
use sf_save::charsave::{Hero, RawRecord};

/// The experience a hero of an imported savegame keeps at most (0x0058A140).
const SAVEGAME_XP_CAP: u32 = 350_000;
/// The purse of an imported savegame's hero, in copper: exactly 500 gold (0x0058A140).
const SAVEGAME_COPPER: u32 = 500 * 10_000;
/// The spell book's chunk in the player database (slot 0, page 9).
const SPELLBOOK_CHUNK: u16 = 0x07D9;
/// The Phoenix Stone and the Shadow Blade, the add-on's two quest items (PLAY-01-09).
const PHOENIX_STONE: u16 = 2814;
const SHADOW_BLADE: u16 = 3764;
/// The plan board the savegame import gives, whatever the hero had (0x0058A140): the plan scrolls
/// of each board page in slot order. The six building pages, then the six unit pages.
const SAVEGAME_PLANS: [(u8, &[u16]); 12] = [
    (
        0x1A,
        &[
            279, 263, 166, 168, 271, 275, 261, 269, 265, 259, 277, 267, 255, 949, 2928, 257, 249,
            273, 251, 253, 170, 247,
        ],
    ),
    (
        0x1B,
        &[
            966, 968, 974, 976, 984, 951, 956, 990, 962, 964, 980, 987, 989, 953, 959, 973, 971,
            961, 955,
        ],
    ),
    (
        0x1C,
        &[
            999, 1007, 1009, 1015, 993, 1002, 1004, 1011, 1013, 2983, 994, 1001, 1017, 997,
        ],
    ),
    (
        0x1D,
        &[
            1027, 1033, 1035, 1039, 2934, 1041, 1047, 1021, 1031, 1029, 1043, 1045, 1019, 1023,
            1049, 2932, 1025, 1037,
        ],
    ),
    (
        0x1E,
        &[
            1057, 1059, 1063, 1067, 1069, 1051, 1061, 1071, 1065, 1053, 2936, 2938, 1055,
        ],
    ),
    (
        0x1F,
        &[
            1080, 1090, 1094, 1096, 1108, 1074, 1084, 1086, 1082, 1092, 1104, 1106, 1113, 1076,
            1103, 1101, 1073, 1078, 1088, 1110,
        ],
    ),
    (0x20, &[1271, 1273, 1261, 1263, 1259, 1265, 1269, 1267]),
    (0x21, &[1285, 1279, 1289, 1275, 1281, 1283, 1287, 1277]),
    (0x22, &[1333, 1337, 1335, 1323, 1325, 1327, 1331, 1329]),
    (0x23, &[1299, 1301, 1297, 1291, 1293, 1295, 1303, 1305]),
    (0x24, &[1339, 1341, 1343, 1345, 1347, 1349, 1351, 1353]),
    (0x25, &[1319, 1311, 1307, 1317, 1313, 1309, 1321, 1315]),
];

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
    /// The item list, in the file's order ([`ImportItem`]: the row's page, place, item, count).
    pub items: Vec<ImportItem>,
    /// The file the avatar was read from.
    pub source: PathBuf,
}

impl ImportedAvatar {
    #[cfg(test)]
    /// The rows of one page.
    pub fn page(&self, page: u8) -> impl Iterator<Item = &ImportItem> {
        self.items.iter().filter(move |row| row.kind == page)
    }

    #[cfg(test)]
    /// The avatar's worn items as `(equipment slot, item id)`.
    pub fn worn(&self) -> Vec<(u8, u16)> {
        self.page(kind::WORN)
            .filter_map(|row| Some((u8::try_from(row.position).ok()?, row.item)))
            .collect()
    }

    #[cfg(test)]
    /// The rows of the item pages (the bag, the scrolls and spells, the runes, the plans).
    pub fn carried(&self) -> impl Iterator<Item = &ImportItem> {
        self.items
            .iter()
            .filter(|row| sf_game::loot::page_capacity(row.kind) > 0)
    }

    /// A one-line account of what was imported, for the log.
    pub fn summary(&self) -> String {
        let count = |pages: std::ops::RangeInclusive<u8>| {
            self.items
                .iter()
                .filter(|row| pages.contains(&row.kind))
                .count()
        };
        format!(
            "{} (level {}, xp {}, school {}, {} worn, {} in the bag, {} spells bar/{} book, {} on \
             the rune board, {} plans, {} copper) from {}",
            self.choice.name,
            self.progress.level,
            self.progress.xp,
            self.choice.archetype.school(),
            count(kind::WORN..=kind::WORN),
            count(kind::BAG..=kind::BAG),
            count(kind::MEMORY..=kind::MEMORY),
            count(9..=9),
            count(kind::HEROES..=kind::WORKERS_LAST),
            count(kind::PLANS..=kind::PLANS_LAST),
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
    let items = items
        .iter()
        .filter_map(|record| {
            Some(ImportItem {
                kind: record.bytes.first().copied()?,
                position: record.lane(1)?,
                item: record.item_id().filter(|item| *item != 0)?,
                count: record.lane(3)?,
            })
        })
        .collect();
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
        items,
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

/// The avatar one **savegame** carries: a character save's hero block and list, else what the
/// add-on's import takes of the map save's player database ([`from_database`]). `addon` is the
/// list's second pass, the `campaign2` folder.
///
/// The add-on's import panel lists the savegames (`0x00A09B70`) and its Accept starts the game
/// from the picked row (`0x00A097B0` copies that row's save into the start record), so the picked
/// file alone decides the hero - never a name looked up again among the folders.
pub fn from_savegame(path: &Path, addon: bool) -> Option<ImportedAvatar> {
    let bytes = std::fs::read(path).ok()?;
    let file = sf_save::SaveFile::parse(&bytes).ok()?;
    if let Some(char_save) = file.char_save() {
        return Some(from_hero(&char_save.hero, &char_save.items, path));
    }
    let db = file.player_db()?;
    from_database(&file, db.player_main.as_ref()?, path, addon)
}

/// Whether a save lies in the first add-on's folder (the import list's second pass).
fn in_addon_folder(path: &Path) -> bool {
    path.parent()
        .and_then(Path::file_name)
        .is_some_and(|dir| dir.eq_ignore_ascii_case("campaign2"))
}

/// What the add-on's import takes of a map save's player database (0x0058A140, SAVE-01-81): the
/// hero block with the experience capped and a purse of 500 gold; the spell book `0x7D9` slot 0;
/// the worn sets `0x7DA` 0..5; the avatar's spell bar `0x7DB` slot 0 (the item import has no
/// place for the companions'); the rune board `0x7E3` 1..7; then the fixed plan board and the
/// start map's quest item. The bag, the scrolls, the carried runes and the hero's own plans stay
/// behind. `None` for the empty block a database without a player carries.
fn from_database(
    save: &sf_save::SaveFile,
    hero: &Hero,
    path: &Path,
    addon: bool,
) -> Option<ImportedAvatar> {
    use sf_gamesave::{herosave, lootsave};
    if hero.name.is_empty() || hero.level == 0 {
        return None;
    }
    let mut imported = from_hero(hero, &[], path);
    imported.progress.xp = imported.progress.xp.min(SAVEGAME_XP_CAP);
    imported.copper = SAVEGAME_COPPER;
    let container = save.dump(&lootsave::db_dump_name(save)?).ok()?;
    let page = |chunk: u16, slot: u16, kind: u8| -> Vec<ImportItem> {
        container
            .chunk(chunk, slot)
            .and_then(|c| lootsave::decode_rows(&c.payload).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.player == sf_gamesave::dbpages::HUMAN_PLAYER && r.item != 0)
            .map(|r| ImportItem {
                kind,
                position: r.slot,
                item: r.item,
                count: r.count,
            })
            .collect()
    };
    let book = page(SPELLBOOK_CHUNK, 0, 9);
    let board = herosave::BOARD_PAGES
        .iter()
        .flat_map(|(slot, kind)| page(herosave::BOARD_CHUNK, *slot, *kind));
    let worn: Vec<ImportItem> = (0u8..6)
        .flat_map(|character| {
            page(
                herosave::EQUIP_CHUNK,
                u16::from(character),
                kind::WORN + character,
            )
        })
        // Only a hero of the first add-on who wears the Shadow Blade himself keeps it.
        .filter(|row| row.item != SHADOW_BLADE || (addon && row.kind == kind::WORN))
        .collect();
    // The quest item of the start map: the Phoenix Stone, on the quest item page, for a hero of the
    // base campaign; the Shadow Blade, in the bag, for one of the first add-on who does not wear it.
    let quest_item = if !addon {
        Some((kind::LAST, PHOENIX_STONE))
    } else {
        let worn = worn.iter().any(|row| row.item == SHADOW_BLADE);
        (!worn).then_some((kind::BAG, SHADOW_BLADE))
    };
    let plans = SAVEGAME_PLANS.iter().flat_map(|(kind, scrolls)| {
        (0u16..).zip(*scrolls).map(|(position, item)| ImportItem {
            kind: *kind,
            position,
            item: *item,
            count: 1,
        })
    });
    // The order the start sends the pages in (0x00589120): the bag, the book, the rune board, the
    // worn sets (a companion's need his hero record), the spell bar, the plans, the quest items
    // (these first here; no other row depends on them).
    imported.items = quest_item
        .map(|(kind, item)| ImportItem {
            kind,
            position: 0,
            item,
            count: 1,
        })
        .into_iter()
        .chain(book)
        .chain(board)
        .chain(worn)
        .chain(page(herosave::MEMORY_CHUNK, 0, kind::MEMORY))
        .chain(plans)
        .collect();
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
                        if let Some(imported) =
                            from_database(&file, hero, &path, in_addon_folder(&path))
                        {
                            fallback = Some((hero.level, imported));
                        }
                    }
                }
            }
        }
    }
    best.map(|(_, _, a)| a).or_else(|| fallback.map(|(_, a)| a))
}

/// Put an imported avatar into a new world: the sheet, the purse, the experience and the ability
/// slots, then the item list through the engine's item import ([`World::import_hero_items`]): the
/// worn items, the item pages, the spell bar, the rune board with its companions and the plan
/// board. `hero` is the figure `choose_hero` made. The world needs its item tables and, for the
/// rune board, its hero tables.
pub fn apply(
    world: &mut World,
    hero: u16,
    units: Option<&sf_game::UnitCatalog>,
    carry: &ImportedAvatar,
) {
    let owner = world
        .figure(hero)
        .map_or(sf_game::avatar::HERO_OWNER, |f| f.owner);
    // The sheet: all 14 base words and the level. The item import's equip check reads the level
    // and the abilities.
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
    }
    world.loot.set_copper(owner, carry.copper);
    world.xp.set_hero(owner, carry.progress);
    if !carry.abilities.is_empty() {
        world.xp.set_abilities(owner, carry.abilities.clone());
    }
    // An imported start applies no starter kit (start mode 3, PLAY-01-07/-10): the pages hold
    // what the list brings and nothing else.
    world
        .loot
        .set_inventory(owner, sf_game::loot::Inventory::default());
    let taken = world.import_hero_items(owner, &carry.items);
    if let (Some(units), Some(figure)) = (units, world.figure_mut(hero)) {
        for (slot, item) in (0u8..).zip(taken.worn) {
            units.equip(figure, slot, item);
        }
    }
    if let Some(worn) = world.figure(hero).map(|f| f.equipment) {
        world.heroes.equipment.insert((owner, 0), worn);
    }
    // The bar is the list's, empty included: the world must not fall back to the school's spells
    // for a hero who carried no spells.
    world.set_spell_memory(owner, 0, Some(hero), taken.memory);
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
            // The plan board, the rune board and a companion's worn item are in the list too.
            record(0x1A, 3, 280, 1),
            record(0x12, 0, 796, 1),
            record(3, 2, 4080, 1),
            // The empty cursor record of the shipped files (kind 0x18).
            record(0x18, 0, 0, 0),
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
        assert_eq!(got.worn(), vec![(1, 684), (2, 578)]);
        // The bag page keeps its two items at their positions; the empty records are dropped.
        let page = |kind| -> Vec<(u16, u16)> {
            got.page(kind).map(|row| (row.position, row.item)).collect()
        };
        assert_eq!(page(1), [(0, 4432), (3, 3662)]);
        assert_eq!(page(9), [(0, 3207)]);
        assert_eq!(page(10), [(0, 3207)]);
        assert_eq!(page(0x1A), [(3, 280)]);
        assert_eq!(page(0x12), [(0, 796)]);
        assert_eq!(page(3), [(2, 4080)]);
        assert!(page(0x18).is_empty());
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
        assert!(got.worn().len() >= 5, "worn: {:?}", got.worn());
        assert!(got.page(1).count() > 200);
        assert!(got.page(9).next().is_some());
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
        // The item import checks every row against the tables; the shell gives a loaded world them.
        world.loot.catalog = catalogs.loot.clone();
        world.heroes.catalog = catalogs.heroes.clone();
        let figure = catalogs
            .new_avatar(&carry.choice, sf_game::Cell::new(10, 10))
            .unwrap();
        let hero = crate::play::choose_hero(&mut world, None, None, Some(figure)).unwrap();
        apply(&mut world, hero, catalogs.units.as_deref(), &carry);
        let figure = world.figure(hero).unwrap();
        assert_eq!(figure.level, 43);
        assert_eq!(world.xp.hero(figure.owner).map(|p| p.xp), Some(1_404_262));
        for (slot, item) in &carry.worn() {
            assert_eq!(figure.equipment[usize::from(*slot)], *item, "slot {slot}");
        }
        assert_eq!(
            world.loot.copper(figure.owner),
            carry.copper,
            "the purse is the save's"
        );
        let bag = world.loot.inventory(figure.owner).unwrap();
        assert_eq!(bag.entries.len(), carry.carried().count());
        assert!(world.has_spell_memory(figure.owner, 0));
    }

    #[test]
    fn the_import_is_not_the_generic_default_hero() {
        let got = from_hero(&block(8, 2), &[], Path::new("x.sav"));
        assert_ne!(got.choice, AvatarChoice::default());
        assert_eq!(got.choice.archetype, Archetype::HeavyFighter);
    }
}
