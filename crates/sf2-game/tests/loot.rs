// SPDX-License-Identifier: GPL-3.0-or-later
//! Loot on the real maps (`SF2-LOOT-*`): the P301 tutorial figure's authored list rolls into the
//! two tutorial items and they can be taken into the avatar's player's store; the roll is the same
//! on every load, consumes one draw per authored entry and leaves the world's stream after exactly
//! those draws; the census over the 20 Shadow Wars maps is the measured 489 lists / 868 entries.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::loot::{LootEntry, LootTake};
use sf2_game::{EntityClass, Product, Rng, World, DEFAULT_PLAYER};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};

/// The 20 Shadow Wars campaign maps (`[data]` the Gold install), by file stem.
const SW_MAPS: [&str; 20] = [
    "p300_westguard",
    "p301_iron_fields",
    "p302_norimar",
    "p303_rushwater_downs",
    "p304_golden_fields",
    "p305_underhall",
    "p306_dun_mora",
    "p307_the_needle",
    "p309_gate_of_swords",
    "p310_uram_gor",
    "p311_fireforge",
    "p312_magnet_stones",
    "p313_crater",
    "p314_tuscari_wasteland",
    "p315_draghlur",
    "p316_shal",
    "p317_crystal_wastes",
    "p318_songglass",
    "p319_crystal_forest",
    "p320_steel_shore",
];

/// The spelling a script uses, as a lookup key (`SF2-PAK-MOUNT`).
fn normalise(path: &str) -> String {
    let mut s = path.replace('/', "\\");
    while let Some(rest) = s.strip_prefix(".\\") {
        s = rest.to_string();
    }
    s.split('\\')
        .map(|part| part.trim_end_matches([' ', '.']))
        .collect::<Vec<_>>()
        .join("\\")
        .to_ascii_lowercase()
}

struct Gold {
    mount: Rc<ProductMount>,
    stack: Rc<LayerStack>,
}

impl Gold {
    fn open() -> Option<Gold> {
        let root =
            PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
        if !root.is_dir() {
            return None;
        }
        let mount = Installs::with_roots(Some(root), None, None)
            .open_campaign(Campaign::ShadowWars)
            .expect("the Gold install mounts");
        let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
        Some(Gold {
            mount: Rc::new(mount),
            stack: Rc::new(stack),
        })
    }

    /// The image of the campaign map whose stem is `stem`.
    fn map(&self, stem: &str) -> Vec<u8> {
        let key = format!("base\\map\\campaign\\{stem}.map");
        self.mount
            .read(&normalise(&key))
            .unwrap_or_else(|_| panic!("{key}"))
    }

    fn world(&self, image: &[u8]) -> World {
        let map = sf2_map::Map::parse(image).expect("the map parses");
        World::load(&map, &self.stack, Product::Gold).expect("the world loads")
    }
}

#[test]
fn the_p301_tutorial_figures_loot_rolls_both_items_and_they_can_be_taken() {
    let Some(gold) = Gold::open() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.world(&gold.map("p301_iron_fields"));

    // The figure the tutorial's Block8 asks the player to loot (`tutorial.lua:599-637`).
    let source = world
        .entities_tagged("SecondEncounter1")
        .next()
        .map(|entity| entity.id)
        .expect("SecondEncounter1 is placed on p301");
    assert_eq!(
        world.entity(source).map(|e| e.class),
        Some(EntityClass::Figure)
    );

    // The authored list (100 %, equipment 259) then (100 %, equipment 258), both certain: chance
    // 100 always drops on the inclusive 0..=100 draw.
    let ids: Vec<u32> = world
        .loot_slots(source)
        .expect("the aspect is rolled at load")
        .iter()
        .map(|slot| slot.id)
        .collect();
    assert_eq!(ids, [259, 258], "record order, both dropped");
    assert!(world
        .loot_slots(source)
        .unwrap_or_default()
        .iter()
        .all(|slot| slot.count == 1));

    // The loot source is the dead figure itself; a live one is not offered.
    assert!(!world.loot_possible(source));
    assert!(
        world.change_health(source, -1.0e9).is_some(),
        "the map's figure has stats"
    );
    assert!(!world.entity(source).expect("still there").alive);
    assert!(world.loot_possible(source), "a dead figure is lootable");

    let looter = world
        .entities_tagged("pl_HumanAvatar")
        .next()
        .or_else(|| {
            world.entities().iter().find(|e| {
                e.alive
                    && e.class == EntityClass::Figure
                    && e.owner.as_deref() == Some(DEFAULT_PLAYER)
            })
        })
        .map(|e| e.id)
        .expect("the human player's figure (the map's avatar) to loot with");
    let player = world
        .entity(looter)
        .and_then(|e| e.owner.clone())
        .expect("an owner");
    assert_eq!(player, DEFAULT_PLAYER, "the avatar's player owns the store");

    // A prop is lootable without dying, and its own authored list rolled at load.
    let prop = world
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Object && world.loot_slots(e.id).is_some())
        .map(|e| e.id)
        .expect("a p301 prop carries loot");
    assert!(world.loot_possible(prop), "an object is always lootable");

    // One slot by key: the first tutorial item lands in the avatar's store.
    let first = world.loot_take(looter, source, Some(0));
    let LootTake::Taken(first) = &first else {
        panic!("the single take answered {first:?}");
    };
    assert_eq!(first.iter().map(|slot| slot.id).collect::<Vec<_>>(), [259]);
    assert_eq!(world.inventory().item_count(&player, 1, 259), 1);
    assert_eq!(
        world
            .loot_slots(source)
            .map(|slots| slots.iter().map(|slot| slot.id).collect::<Vec<_>>()),
        Some(vec![258]),
        "the other slot stays"
    );

    // Then the rest: the emptied source loses its aspect.
    let taken = world.loot_take(looter, source, None);
    let LootTake::Taken(slots) = &taken else {
        panic!("the take answered {taken:?}");
    };
    assert_eq!(slots.iter().map(|slot| slot.id).collect::<Vec<_>>(), [258]);
    assert_eq!(world.inventory().item_count(&player, 1, 258), 1);
    assert!(
        world.loot_slots(source).is_none(),
        "the last slot deletes the aspect"
    );
    assert_eq!(world.loot_take(looter, source, None), LootTake::Nothing);
}

#[test]
fn the_roll_is_the_same_on_every_load_and_draws_once_per_authored_entry() {
    let Some(gold) = Gold::open() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let image = gold.map("p301_iron_fields");
    let one = gold.world(&image);
    let two = gold.world(&image);

    // Every entity's slots and the stream's words agree between the two loads.
    assert_eq!(one.rng(), two.rng());
    let mut authored = 0usize;
    for entity in one.entities() {
        let a = one.loot_slots(entity.id);
        let b = two.loot_slots(entity.id);
        assert_eq!(a, b, "entity {}", entity.id.0);
        if let Some(entries) = one.loot().entries(entity.id) {
            authored += entries.len();
        }
    }
    assert!(
        one.loot().len() >= 9,
        "p301 carries 9 loot aspects, saw {}",
        one.loot().len()
    );

    // One draw per authored entry, in the engine's order, and nothing else draws at load: the
    // stream is exactly `authored` draws of bound 100 from the load's start state.
    let mut expected = Rng::stand_in();
    for _ in 0..authored {
        expected.draw(100);
    }
    assert_eq!(*one.rng(), expected, "{authored} entries, {authored} draws");
}

/// The census the research lane measured (`sf2lootR`): 489 lists and 868 entries over the 20
/// Shadow Wars maps. Heavy: it parses all 20 maps.
#[test]
#[ignore = "heavy: reads the 20 Shadow Wars maps of the Gold install, about 3 s plus the PAK mount"]
fn the_shadow_wars_maps_carry_the_measured_loot_census() {
    let Some(gold) = Gold::open() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (mut object_lists, mut object_entries) = (0usize, 0usize);
    let (mut figure_lists, mut figure_entries) = (0usize, 0usize);
    for stem in SW_MAPS {
        let image = gold.map(stem);
        let map = sf2_map::Map::parse(&image).expect("the map parses");
        let objects = sf2_map::Objects::parse(map.chunk(1001).expect("chunk 1001").raw())
            .expect("the object chunk parses");
        for object in objects.objects() {
            let lists_here: Vec<&sf2_map::Loot> = object
                .entity()
                .aspects()
                .iter()
                .filter_map(sf2_map::Aspect::loot)
                .collect();
            assert!(lists_here.len() <= 1, "{stem}: more than one loot aspect");
            for loot in lists_here {
                object_lists += 1;
                object_entries += loot.entries().len();
                for entry in loot.entries() {
                    let entry = LootEntry::from_map(entry);
                    assert!(entry.chance <= 100, "{stem}: chance {}", entry.chance);
                    assert!((1..=3).contains(&entry.kind), "{stem}: kind {}", entry.kind);
                    if entry.kind == 2 {
                        assert!(
                            (1..=40).contains(&entry.level),
                            "{stem}: a generic level outside 1..=40"
                        );
                    }
                }
            }
        }
        let figures = sf2_map::Figures::parse(map.chunk(1007).expect("chunk 1007").raw())
            .expect("the figure chunk parses");
        for figure in figures.figures() {
            let lists_here: Vec<&sf2_map::Loot> = figure
                .entity()
                .aspects()
                .iter()
                .filter_map(sf2_map::Aspect::loot)
                .collect();
            assert!(lists_here.len() <= 1, "{stem}: more than one loot aspect");
            for loot in lists_here {
                figure_lists += 1;
                figure_entries += loot.entries().len();
            }
        }
    }
    // The per-chunk split of the census, then its totals.
    assert_eq!(
        (object_lists, figure_lists, object_entries, figure_entries),
        (328, 161, 644, 224)
    );
    assert_eq!(
        (object_lists + figure_lists, object_entries + figure_entries),
        (489, 868)
    );
}
