// SPDX-License-Identifier: GPL-3.0-or-later
//! The new-campaign avatar against the T-001 hero's first engine record (FIG-STAT-T3).
//! Skips without the install or the trace.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::{Archetype, AttributeId, AvatarChoice, Cell, Figure, StarterKit, UnitCatalog};

/// The hero's slot in T-001 (the script made it at tick 2).
const HERO_SLOT: u16 = 167;

fn catalog_and_kit(choice: &AvatarChoice) -> Option<(UnitCatalog, StarterKit)> {
    let install = common::install_root()?;
    let cff = install.join("data").join("GameData.cff");
    if !cff.is_file() {
        return None;
    }
    let catalog = UnitCatalog::from_database(&sf_data::Database::load(&cff).unwrap());
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<_> = std::fs::read_dir(install.join("pak"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in &paks {
        vfs.add_pak("", pak).unwrap();
    }
    let bytes = vfs
        .read_virtual(&choice.archetype.kit_path(choice.spec))
        .ok()?;
    let kit = StarterKit::from_des(&sf_assets::DesDocument::parse(&bytes).unwrap());
    Some((catalog, kit))
}

fn engine_hero() -> Option<Figure> {
    let mut first = None;
    let found = common::replay_ticks("T-001", |view| {
        if first.is_none() {
            first = view
                .changed
                .iter()
                .find(|(i, _)| *i == HERO_SLOT)
                .map(|(_, f)| f.clone());
        }
    });
    found.then_some(first).flatten()
}

#[test]
fn the_default_avatar_is_the_t001_hero() {
    let choice = AvatarChoice::default();
    assert_eq!(choice.archetype, Archetype::BlackMage);
    let (Some((catalog, kit)), Some(engine)) = (catalog_and_kit(&choice), engine_hero()) else {
        println!("skip: no install or trace");
        return;
    };
    assert_eq!(kit.equipment, vec![(1, 684), (2, 578)]);
    let made = catalog.build_avatar(&choice, &kit, engine.cell);

    assert_eq!((made.level, made.race, made.owner), (1, 0, 1));
    assert_eq!(made.unit_id, engine.unit_id);
    assert_eq!(made.equipment, engine.equipment);
    println!("melee {:?} engine {:?}", made.melee, engine.melee);
    assert_eq!(made.melee, engine.melee);
    assert_eq!(made.ranged, engine.ranged);
    for id in AttributeId::ALL {
        let (a, b) = (made.stats.get(id), engine.stats.get(id));
        assert_eq!(
            (a.base, a.equip, a.buff, a.kind, a.used),
            (b.base, b.equip, b.buff, b.kind, b.used),
            "{id:?}"
        );
    }
    // The values the HUD shows.
    let s = &made.stats;
    assert_eq!((s.life.max(), s.mana.max(), s.stamina.max()), (25, 40, 25));
    assert_eq!(
        (
            s.strength.max(),
            s.agility.max(),
            s.dexterity.max(),
            s.intelligence.max(),
            s.wisdom.max(),
            s.charisma.max()
        ),
        (25, 25, 25, 30, 40, 40)
    );
    assert_eq!(s.armor.max(), 12);
    assert_eq!(
        (s.walk_speed.max(), s.fight_speed.max(), s.cast_speed.max()),
        (100, 100, 100)
    );
}

#[test]
fn another_school_wears_its_own_kit() {
    let mut choice = AvatarChoice::default();
    choice.set_archetype(Archetype::HeavyFighter);
    let Some((catalog, kit)) = catalog_and_kit(&choice) else {
        println!("skip: no install");
        return;
    };
    let hero = catalog.build_avatar(&choice, &kit, Cell::new(5, 5));
    assert_eq!(hero.equipment[1], 2341, "sk_0201: the two-handed sword");
    assert!(hero.melee.max_damage > 0);
}

/// SCRIPT-01-14: a new Greyfell puts the avatar where T-001's engine did on tick 2: two cells in
/// front of the start monument, not on the map's first start point (the bindstone at (62,249)).
#[test]
fn a_new_campaign_starts_the_avatar_where_t001_did() {
    let (Some(map), Some(engine)) = (
        common::corpus_map("map/campaign/000_Greyfell.map"),
        engine_hero(),
    ) else {
        println!("skip: no corpus or trace");
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let start = sf_game::campaign_start_cell(&doc, 512).unwrap();
    assert_eq!(start, engine.cell);
    assert_eq!(start, Cell::new(69, 265));
    let bindstone = doc.views.start_points.first().unwrap();
    assert_ne!((bindstone.w0, bindstone.w1), (start.x, start.y));
}
