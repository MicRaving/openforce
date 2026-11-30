// SPDX-License-Identifier: GPL-3.0-or-later
//! The catalogue's rules over a synthetic database, and the shipped counts over the corpus.

use std::collections::BTreeMap;
use std::path::Path;

use sf_data::Database;

use super::*;
use crate::dbedit::model::testutil::cff;

/// Bytes written at an offset of a record.
fn put(row: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(dst) = row.get_mut(at..at + bytes.len()) {
        dst.copy_from_slice(bytes);
    }
}

fn text(id: u16, content: &str) -> Vec<u8> {
    let mut row = vec![0u8; 566];
    put(&mut row, 0, &id.to_le_bytes());
    put(&mut row, 2, &[1]); // LanguageID 1
    put(&mut row, 54, content.as_bytes());
    row
}

fn race(id: u8, name: u16) -> Vec<u8> {
    let mut row = vec![0u8; 27];
    put(&mut row, 0, &[id]);
    put(&mut row, 7, &name.to_le_bytes());
    row
}

fn building(id: u16, race: u8, workers: u8, name: u16) -> Vec<u8> {
    let mut row = vec![0u8; 23];
    put(&mut row, 0, &id.to_le_bytes());
    put(&mut row, 2, &[race, workers, 0]);
    put(&mut row, 7, &name.to_le_bytes());
    row
}

fn creature(id: u16, level: u16, race: u8) -> Vec<u8> {
    let mut row = vec![0u8; 47];
    put(&mut row, 0, &id.to_le_bytes());
    put(&mut row, 2, &level.to_le_bytes());
    put(&mut row, 4, &[race]);
    row
}

fn unit(id: u16, creo: u16, name: u16) -> Vec<u8> {
    let mut row = vec![0u8; 64];
    put(&mut row, 0, &id.to_le_bytes());
    put(&mut row, 2, &name.to_le_bytes());
    put(&mut row, 4, &creo.to_le_bytes());
    row
}

fn item(id: u16, kind: u8, sub: u8, name: u16, creo: u16, unit: u16, building: u16) -> Vec<u8> {
    let mut row = vec![0u8; 22];
    put(&mut row, 0, &id.to_le_bytes());
    put(&mut row, 2, &[kind, sub]);
    put(&mut row, 4, &name.to_le_bytes());
    put(&mut row, 6, &creo.to_le_bytes());
    put(&mut row, 8, &unit.to_le_bytes());
    put(&mut row, 10, &building.to_le_bytes());
    row
}

fn item_ui(id: u16, count: u8, mesh: &str) -> Vec<u8> {
    let mut row = vec![0u8; 69];
    put(&mut row, 0, &id.to_le_bytes());
    put(&mut row, 2, &[count]);
    put(&mut row, 3, mesh.as_bytes());
    row
}

fn object(id: u16, flags: u8, group: &str, amount: u16) -> Vec<u8> {
    let mut row = vec![0u8; 54];
    put(&mut row, 0, &id.to_le_bytes());
    put(&mut row, 4, &[flags]);
    put(&mut row, 7, group.as_bytes());
    put(&mut row, 48, &amount.to_le_bytes());
    row
}

fn spell_line(id: u16, name: u16, school: u8, flags: u8, mesh: &str) -> Vec<u8> {
    let mut row = vec![0u8; 75];
    put(&mut row, 0, &id.to_le_bytes());
    put(&mut row, 2, &name.to_le_bytes());
    put(&mut row, 4, &[flags, school]);
    put(&mut row, 9, mesh.as_bytes());
    row
}

fn spell(id: u16, line: u16, skill: u8, level: u8) -> Vec<u8> {
    let mut row = vec![0u8; 76];
    put(&mut row, 0, &id.to_le_bytes());
    put(&mut row, 2, &line.to_le_bytes());
    put(&mut row, 4, &[0, 0, 0, skill, 0, level]);
    row
}

fn unit_cost(unit: u16) -> Vec<u8> {
    let mut row = vec![0u8; 4];
    put(&mut row, 0, &unit.to_le_bytes());
    put(&mut row, 2, &[1, 10]);
    row
}

fn object_loot(object: u16) -> Vec<u8> {
    let mut row = vec![0u8; 11];
    put(&mut row, 0, &object.to_le_bytes());
    put(&mut row, 2, &[1]);
    put(&mut row, 3, &702u16.to_le_bytes());
    put(&mut row, 5, &[30]);
    row
}

/// A small database with one row of every kind, and every role the categories derive.
pub(crate) fn fixture() -> Database {
    let texts = [
        (100, "Human"),
        (101, "Dwarf"),
        (102, "Animals"),
        (200, "Woodcutter's hut"),
        (201, "Tower"),
        (202, "Human Headquarters"),
        (203, "Wolf"),
        (204, "Peasant"),
        (205, "Orc Warrior"),
        (206, "Human Worker"),
        (207, "Tree"),
        (208, "Chest"),
        (209, "Sword"),
        (210, "Helmet"),
        (211, "Fireball"),
        (212, "Healing"),
        (213, "Scroll of Fire"),
        (214, "Hut building plan"),
        (215, "Warrior plan"),
        (216, "Iron deposit"),
        (217, "Sword Rune"),
        (218, "Hero Rune"),
        (219, "Hero"),
    ];
    let mut text_payload = Vec::new();
    for (id, content) in texts {
        text_payload.extend_from_slice(&text(id, content));
    }
    let races: Vec<Vec<u8>> = vec![race(1, 100), race(2, 101), race(9, 102)];
    let buildings: Vec<Vec<u8>> = vec![
        building(4, 1, 2, 200),
        building(13, 1, 0, 201),
        building(1, 1, 0, 202),
    ];
    let creatures: Vec<Vec<u8>> = vec![
        creature(137, 1, 1),
        creature(138, 5, 1),
        creature(139, 1, 1),
        creature(900, 3, 9),
        creature(901, 10, 1),
    ];
    let units: Vec<Vec<u8>> = vec![
        unit(1001, 137, 206),
        unit(1002, 138, 205),
        unit(1003, 900, 203),
        unit(1004, 0, 204),
        unit(1005, 139, 204),
        unit(1006, 901, 219),
    ];
    let items: Vec<Vec<u8>> = vec![
        item(700, 2, 1, 217, 137, 0, 0),
        item(701, 2, 0, 218, 901, 0, 0),
        item(702, 1, 7, 209, 0, 0, 0),
        item(703, 1, 1, 210, 0, 0, 0),
        item(704, 4, 0, 213, 0, 0, 0),
        item(705, 9, 0, 214, 0, 0, 4),
        item(706, 8, 0, 215, 0, 1002, 0),
    ];
    let uis: Vec<Vec<u8>> = vec![
        item_ui(702, 1, "ui_item_sword"),
        item_ui(704, 1, "ui_item_scroll"),
        item_ui(704, 2, "ui_item_fire_picture"),
        item_ui(705, 2, "ui_item_hut_picture"),
        item_ui(706, 2, "ui_item_unit_picture"),
    ];
    let objects: Vec<Vec<u8>> = vec![
        object(0x210, 0, "nature_tree", 100),
        object(1011, 0x80, "Loot/Chest Generic", 0),
        object(0x610, 0, "resource_ore", 50),
        object(50, 0, "Townstuff/Other", 0),
        object(51, 0, "Townstuff/Corpse", 0),
    ];
    let lines: Vec<Vec<u8>> = vec![
        spell_line(18, 211, 3, 0x04, "ui_spell_pain"),
        spell_line(19, 212, 0, 0, ""),
    ];
    let spells: Vec<Vec<u8>> = vec![spell(300, 18, 1, 1), spell(301, 18, 1, 2)];
    let costs: Vec<Vec<u8>> = vec![unit_cost(1002)];
    let loot: Vec<Vec<u8>> = vec![object_loot(1011)];
    let payload = |rows: &[Vec<u8>]| rows.iter().flat_map(|r| r.clone()).collect::<Vec<u8>>();
    let image = cff(&[
        (2016, 1, text_payload),
        (2022, 1, payload(&races)),
        (2029, 1, payload(&buildings)),
        (2005, 1, payload(&creatures)),
        (2024, 1, payload(&units)),
        (2003, 1, payload(&items)),
        (2012, 1, payload(&uis)),
        (2050, 1, payload(&objects)),
        (2054, 1, payload(&lines)),
        (2002, 1, payload(&spells)),
        (2028, 1, payload(&costs)),
        (2065, 1, payload(&loot)),
    ]);
    Database::parse(&image).expect("the fixture database parses")
}

fn entry(catalog: &Catalog, kind: Kind, id: u16) -> &Entry {
    catalog.entry(kind, id).expect("the entry exists")
}

#[test]
fn every_kind_of_the_fixture_has_its_rows() {
    let catalog = Catalog::from_database(&fixture());
    let counts = catalog.counts();
    assert_eq!(counts.get(&Kind::Buildings), Some(&3));
    assert_eq!(counts.get(&Kind::Units), Some(&6));
    assert_eq!(counts.get(&Kind::Objects), Some(&5));
    assert_eq!(counts.get(&Kind::Items), Some(&7));
    assert_eq!(counts.get(&Kind::Spells), Some(&2));
}

#[test]
fn a_building_names_its_race_and_the_engine_s_work() {
    let catalog = Catalog::from_database(&fixture());
    let hut = entry(&catalog, Kind::Buildings, 4);
    assert_eq!(hut.name, "Woodcutter's hut");
    assert!(hut.has_category("race:human"));
    assert!(hut.has_category("function:woodcutter"));
    assert!(hut.subtitle.contains("Human"));
    let headquarters = entry(&catalog, Kind::Buildings, 1);
    assert!(headquarters.has_category("function:headquarters"));
    let tower = entry(&catalog, Kind::Buildings, 13);
    assert!(tower.has_category("function:tower"));
}

#[test]
fn a_unit_s_role_comes_from_the_rune_and_cost_tables() {
    let catalog = Catalog::from_database(&fixture());
    assert!(entry(&catalog, Kind::Units, 1001).has_category("role:worker"));
    assert!(entry(&catalog, Kind::Units, 1002).has_category("role:army"));
    assert!(entry(&catalog, Kind::Units, 1006).has_category("role:hero"));
    // A creature of a race with no buildings is a creature, not an NPC.
    assert!(entry(&catalog, Kind::Units, 1003).has_category("role:creature"));
    // A unit of a playable race that no cost row names is an NPC.
    assert!(entry(&catalog, Kind::Units, 1005).has_category("role:npc"));
    assert!(entry(&catalog, Kind::Units, 1004).has_category("role:produced"));
    // The race labels use the race table's own text.
    assert!(entry(&catalog, Kind::Units, 1003).has_category("race:animals"));
}

#[test]
fn an_object_takes_its_group_and_its_engine_kind() {
    let catalog = Catalog::from_database(&fixture());
    let tree = entry(&catalog, Kind::Objects, 0x210);
    assert!(tree.has_category("group:nature-tree"));
    assert!(tree.has_category("kind:tree"));
    assert!(tree.has_category("resource:harvestable"));
    let chest = entry(&catalog, Kind::Objects, 1011);
    assert!(chest.has_category("kind:chest"));
    assert!(chest.has_category("loot:lootable"));
    let iron = entry(&catalog, Kind::Objects, 0x610);
    assert!(iron.has_category("kind:iron"));
    let decor = entry(&catalog, Kind::Objects, 50);
    assert!(decor.has_category("kind:decoration"));
    let corpse = entry(&catalog, Kind::Objects, 51);
    assert!(corpse.has_category("kind:corpse"));
}

#[test]
fn an_item_takes_its_type_and_documented_subtype() {
    let catalog = Catalog::from_database(&fixture());
    let sword = entry(&catalog, Kind::Items, 702);
    assert!(sword.has_category("type:equipment"));
    assert!(sword.has_category("subtype:one-handed"));
    let helmet = entry(&catalog, Kind::Items, 703);
    assert!(helmet.has_category("subtype:helmet"));
    let scroll = entry(&catalog, Kind::Items, 704);
    assert!(scroll.has_category("type:scroll"));
    // The scroll's own icon is its base and the picture layer, in `Count` order.
    assert_eq!(
        scroll.icon,
        IconSpec::Ui(vec![
            "ui_item_scroll".to_string(),
            "ui_item_fire_picture".to_string()
        ])
    );
    // A plan item's picture is the building's icon.
    let hut = entry(&catalog, Kind::Buildings, 4);
    assert_eq!(
        hut.icon,
        IconSpec::Ui(vec!["ui_item_hut_picture".to_string()])
    );
    let warrior = entry(&catalog, Kind::Units, 1002);
    assert_eq!(
        warrior.icon,
        IconSpec::Ui(vec!["ui_item_unit_picture".to_string()])
    );
    // Objects have no UI art: the grid asks for a static thumbnail of the library mesh.
    assert!(matches!(
        entry(&catalog, Kind::Objects, 0x210).icon,
        IconSpec::Static { chunk: OBJECTS, .. }
    ));
}

#[test]
fn a_spell_is_a_line_with_its_school_and_levels() {
    let catalog = Catalog::from_database(&fixture());
    let pain = entry(&catalog, Kind::Spells, 18);
    assert_eq!(pain.name, "Fireball");
    assert!(pain.has_category("school:black"));
    assert!(pain.has_category("effect:aura"));
    assert!(pain.has_category("use:castable"));
    assert!(pain.subtitle.contains("levels 1-2"), "{}", pain.subtitle);
    assert_eq!(pain.icon, IconSpec::Ui(vec!["ui_spell_pain".to_string()]));
    let heal = entry(&catalog, Kind::Spells, 19);
    assert!(heal.has_category("school:none"));
    assert!(heal.has_category("use:unused"));
    assert!(heal.icon.is_empty());
}

#[test]
fn the_search_matches_name_id_and_category() {
    let catalog = Catalog::from_database(&fixture());
    let mut filter = Filter {
        search: "orc".to_string(),
        ..Filter::default()
    };
    let hits = catalog.filtered(Kind::Units, &filter);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, 1002);
    filter.search = "1003".to_string();
    assert_eq!(catalog.filtered(Kind::Units, &filter).len(), 1);
    filter.search = "creature".to_string();
    assert_eq!(catalog.filtered(Kind::Units, &filter).len(), 1);
    filter.search = "  ORC  ".to_string();
    assert_eq!(catalog.filtered(Kind::Units, &filter).len(), 1);
    filter.search = String::new();
    assert_eq!(catalog.filtered(Kind::Units, &filter).len(), 6);
}

#[test]
fn the_flyout_narrows_inside_a_group_and_across_groups() {
    let catalog = Catalog::from_database(&fixture());
    let mut filter = Filter::default();
    filter.chosen.insert("role:worker".to_string());
    let hits = catalog.filtered(Kind::Units, &filter);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, 1001);
    // Two roles are alternatives inside the role group.
    filter.chosen.insert("role:hero".to_string());
    assert_eq!(catalog.filtered(Kind::Units, &filter).len(), 2);
    // A second group must be met too.
    filter.chosen.insert("race:animals".to_string());
    assert_eq!(catalog.filtered(Kind::Units, &filter).len(), 0);
    filter.chosen.remove("race:animals");
    filter.chosen.insert("race:human".to_string());
    assert_eq!(catalog.filtered(Kind::Units, &filter).len(), 2);
}

#[test]
fn the_placed_set_filters_without_hiding_the_rest() {
    let catalog = Catalog::from_database(&fixture());
    let mut placed = PlacedSet::default();
    placed.insert(Kind::Units, 1002);
    let filter = Filter {
        placed_only: true,
        ..Filter::default()
    };
    let hits: Vec<&Entry> = catalog
        .entries(Kind::Units)
        .iter()
        .filter(|entry| filter.matches_on(entry, Some(&placed)))
        .collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, 1002);
    // Without a set the toggle does not filter (the caller has no map open).
    assert!(filter.matches(entry(&catalog, Kind::Units, 1001)));
}

#[test]
fn the_category_summaries_count_every_entry() {
    let catalog = Catalog::from_database(&fixture());
    for kind in Kind::ALL {
        let summaries = catalog.categories(kind);
        assert!(!summaries.is_empty(), "{} has categories", kind.title());
        for entry in catalog.entries(kind) {
            for category in &entry.categories {
                let summary = summaries
                    .iter()
                    .find(|summary| summary.category.id == category.id)
                    .expect("every category is in the summary");
                assert!(summary.count >= 1);
                assert_eq!(summary.category.label, category.label);
            }
        }
    }
}

#[test]
fn race_labels_drop_the_tables_kind_prefix() {
    assert_eq!(plain_race_name("Player Race Human"), "Human");
    assert_eq!(plain_race_name("Clan Orc 1 (Grarg)"), "Orc 1 (Grarg)");
    assert_eq!(plain_race_name("Animal Wolf"), "Wolf");
    assert_eq!(
        plain_race_name("ClanHuman 12 (Normal Merchants)"),
        "Human 12 (Normal Merchants)"
    );
    assert_eq!(plain_race_name("MP Enemies"), "Enemies");
    assert_eq!(plain_race_name("Lasura"), "Lasura");
    assert_eq!(plain_race_name(""), "");
}

/// The shipped install: the counts the panel shows, and every entry's shape. Corpus-skipped.
#[test]
fn corpus_every_kind_loads_with_names_and_categories() {
    let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
        println!("skip: SPELLFORCE_INSTALL is not set");
        return;
    };
    let path = Path::new(&install)
        .join("shard0")
        .join("data")
        .join("GameData.cff");
    let db = Database::load(&path)
        .or_else(|_| Database::load(&Path::new(&install).join("data").join("GameData.cff")));
    let Ok(db) = db else {
        println!("skip: the install's database does not load");
        return;
    };
    let catalog = Catalog::from_database(&db);
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for kind in Kind::ALL {
        counts.insert(kind.key(), catalog.entries(kind).len());
        for entry in catalog.entries(kind) {
            assert!(
                !entry.name.trim().is_empty(),
                "{} {} has a name",
                kind.key(),
                entry.id
            );
            assert!(
                !entry.categories.is_empty(),
                "{} {} has a category",
                kind.key(),
                entry.id
            );
        }
        let mut lines: Vec<String> = catalog
            .categories(kind)
            .iter()
            .map(|summary| format!("{}={}", summary.category.id, summary.count))
            .collect();
        lines.sort();
        println!("{}: {:?}", kind.key(), counts.get(kind.key()));
        println!("  categories: {}", lines.join(", "));
    }
    // The shipped v1.66 counts (the corpus of 2026-11-09); a different install fails here, not
    // silently.
    assert_eq!(counts.get("buildings"), Some(&207));
    assert_eq!(counts.get("units"), Some(&2617));
    assert_eq!(counts.get("objects"), Some(&1658));
    assert_eq!(counts.get("items"), Some(&7101));
    assert_eq!(counts.get("spells"), Some(&236));
    // The categories the rules derive, on the same corpus.
    let count = |kind: Kind, id: &str| {
        catalog
            .categories(kind)
            .iter()
            .find(|summary| summary.category.id == id)
            .map_or(0, |summary| summary.count)
    };
    assert_eq!(count(Kind::Buildings, "function:headquarters"), 18);
    assert_eq!(count(Kind::Buildings, "function:tower"), 32);
    assert_eq!(count(Kind::Buildings, "function:woodcutter"), 5);
    assert_eq!(count(Kind::Buildings, "function:upgrades"), 31);
    assert_eq!(count(Kind::Units, "role:worker"), 8);
    assert_eq!(count(Kind::Units, "role:hero"), 2);
    assert_eq!(count(Kind::Units, "role:army"), 87);
    assert_eq!(count(Kind::Units, "role:npc"), 34);
    assert_eq!(count(Kind::Units, "race:human"), 12);
    assert_eq!(count(Kind::Objects, "kind:chest"), 507);
    assert_eq!(count(Kind::Objects, "kind:corpse"), 22);
    assert_eq!(count(Kind::Objects, "kind:tree"), 87);
    assert_eq!(count(Kind::Objects, "kind:monument"), 7);
    assert_eq!(count(Kind::Objects, "resource:harvestable"), 156);
    assert_eq!(count(Kind::Items, "type:scroll"), 1904);
    assert_eq!(count(Kind::Items, "subtype:two-handed"), 180);
    assert_eq!(count(Kind::Items, "type:other"), 20);
    assert_eq!(count(Kind::Spells, "school:black"), 58);
    assert_eq!(count(Kind::Spells, "use:unused"), 9);
}

/// The text table spells the avatar races "Player Race Human"; the names the editor shows are
/// "Human", "Elf", … (chunk 2016 ids 186..191). One rule covers this and the other kinds' prefixes
/// ([`plain_race_name`]).
#[test]
fn a_player_race_loses_the_words_player_race() {
    assert_eq!(plain_race_name("Player Race Human"), "Human");
    assert_eq!(plain_race_name("Player Race Darkelf"), "Darkelf");
    assert_eq!(plain_race_name("Player race Elf"), "Elf");
    assert_eq!(plain_race_name("  Player Race Elf  "), "Elf");
    assert_eq!(plain_race_name("Boar Breeding"), "Boar Breeding");
    assert_eq!(plain_race_name(""), "");
    // The category slug follows the name.
    assert_eq!(slug(&plain_race_name("Player Race Human")), "human");
}
