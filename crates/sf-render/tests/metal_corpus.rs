// SPDX-License-Identifier: GPL-3.0-or-later
//! The material rule (RENDER-01-24) over the real install. Skips without
//! `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::scene::{material_class, MaterialClass};
use sf_render::Art;
use std::path::PathBuf;

fn install() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn database(install: &std::path::Path) -> Option<sf_data::Database> {
    sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()
}

fn art(install: &std::path::Path, db: &sf_data::Database) -> Option<Art> {
    Art::open(install, db).ok()
}

fn weapon_material(db: &sf_data::Database, item: u16) -> u16 {
    db.table(2015)
        .and_then(|t| t.find_u16("ItemID", item).into_iter().next())
        .and_then(|r| r.u16("WeaponMaterial"))
        .unwrap_or(0)
}

/// The first material stage of the mesh's first `.msb`.
fn texture_of(art: &Art, mesh: &str) -> Option<String> {
    let bytes = art.read(&format!("mesh/{mesh}.msb"))?;
    let doc = sf_assets::MsbDocument::parse(&bytes).ok()?;
    doc.submeshes.first()?.material_texture_name()
}

fn class(art: &Art, db: &sf_data::Database, item: u16) -> MaterialClass {
    let Some(mesh) = art.item_mesh(item, false).filter(|m| !m.is_empty()) else {
        return material_class(weapon_material(db, item), None, None);
    };
    let texture = texture_of(art, mesh);
    material_class(weapon_material(db, item), Some(mesh), texture.as_deref())
}

#[test]
fn chunk_2064_is_the_seven_weapon_materials() {
    let Some(install) = install() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(db) = database(&install) else {
        eprintln!("skipped: no GameData.cff");
        return;
    };
    let table = db.table(2064).expect("chunk 2064");
    let mut rows: Vec<(u16, String)> = table
        .iter()
        .filter_map(|r| Some((r.u16("ID")?, db.text(r.u16("StringID")?, 1)?)))
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [
            (1, "defaultweaponmaterial".to_string()),
            (2, "WeaponMaterial Fist".to_string()),
            (3, "WeaponMaterial Wood".to_string()),
            (4, "WeaponMaterial Stone".to_string()),
            (5, "WeaponMaterial Metal".to_string()),
            (6, "WeaponMaterial MagicMetal".to_string()),
            (7, "WeaponMaterial Bone".to_string()),
        ]
    );
}

#[test]
fn the_weapon_test_vectors_are_labelled_by_their_own_column() {
    let Some(install) = install() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(db) = database(&install) else {
        eprintln!("skipped: no GameData.cff");
        return;
    };
    let Some(art) = art(&install, &db) else {
        eprintln!("skipped: no paks");
        return;
    };
    // RENDER-01-24's weapon vectors: item, `WeaponMaterial`, class.
    let vectors = [
        (27, 5, MaterialClass::Metal),   // Flameblade Dagger
        (28, 5, MaterialClass::Metal),   // Flameblade Sword
        (31, 5, MaterialClass::Metal),   // Moonshade
        (3739, 6, MaterialClass::Metal), // Moonsilver Axe
        (3740, 6, MaterialClass::Metal), // Mighty Moonsilver Axe
        (328, 3, MaterialClass::Other),  // NPC Holzkeule
        (678, 3, MaterialClass::Other),  // Birchwood Staff
        (350, 4, MaterialClass::Other),  // NPC Steinhammer
        (1190, 4, MaterialClass::Other), // NPC Ogerhammer aus Stein
        (71, 7, MaterialClass::Other),   // NPC Knochenaxt
        (365, 7, MaterialClass::Other),  // NPC Totenkopfzepter
        (131, 1, MaterialClass::Other),  // Fist of Human Military Unit
        (2721, 2, MaterialClass::Other), // Claw of Succubus
        (3181, 1, MaterialClass::Other), // Northlight
        (4094, 5, MaterialClass::Glass), // Froststar (crystal)
        (4095, 5, MaterialClass::Glass), // Icewind (crystal)
        (4206, 3, MaterialClass::Glass), // Crystal Staff (wood shaft, crystal head)
    ];
    for (item, material, want) in vectors {
        assert_eq!(weapon_material(&db, item), material, "item {item}");
        assert_eq!(class(&art, &db, item), want, "item {item}");
    }
}

#[test]
fn the_armour_test_vectors_use_the_worn_mesh_name() {
    let Some(install) = install() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(db) = database(&install) else {
        eprintln!("skipped: no GameData.cff");
        return;
    };
    let Some(art) = art(&install, &db) else {
        eprintln!("skipped: no paks");
        return;
    };
    // Armour has no material column (ITEM-01-10), so the worn mesh names it (RENDER-01-24).
    let vectors = [
        (385, MaterialClass::Metal),  // Chest of MainChar, plate silver
        (540, MaterialClass::Metal),  // Dawn Greaves, plate
        (546, MaterialClass::Metal),  // Knight's Greaves, plate silver
        (542, MaterialClass::Metal),  // Iridian Greaves, chain
        (534, MaterialClass::Metal),  // Windsteel Greaves, leather_plate
        (80, MaterialClass::Metal),   // Bone Trousers, chain_plate_bones
        (527, MaterialClass::Other),  // Practice Helmet, leather
        (528, MaterialClass::Other),  // Suede trousers, leather
        (533, MaterialClass::Other),  // Fine Cloth Pants, cloth
        (704, MaterialClass::Glass),  // Shield of Galeritus, crystal
        (4444, MaterialClass::Glass), // Mana Crystal, crystal
        (710, MaterialClass::Metal),  // Crystal Mageshield, mithrill
        (705, MaterialClass::Other),  // Bone Shield, bone
    ];
    for (item, want) in vectors {
        assert_eq!(weapon_material(&db, item), 0, "armour item {item}");
        assert_eq!(class(&art, &db, item), want, "item {item}");
    }
}

#[test]
fn the_item_column_separates_items_that_share_a_mesh_and_texture() {
    let Some(install) = install() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(db) = database(&install) else {
        eprintln!("skipped: no GameData.cff");
        return;
    };
    let Some(art) = art(&install, &db) else {
        eprintln!("skipped: no paks");
        return;
    };
    // 1208 (default), 3739 (MagicMetal) and 4430 (Metal) all draw
    // `equipment_weapon_axe_mithrill`; only the column tells them apart.
    let axe = [
        (1208, MaterialClass::Other),
        (3739, MaterialClass::Metal),
        (4430, MaterialClass::Metal),
    ];
    for (item, want) in axe {
        assert_eq!(
            art.item_mesh(item, false),
            Some("equipment_weapon_axe_mithrill")
        );
        assert_eq!(class(&art, &db, item), want, "item {item}");
    }
    // 682 (Wood), 365 (Bone) and 2673 (Metal) all draw the same mage staff mesh; its first
    // texture is the shared `..._id1`/`..._id2` variant.
    let staff = [
        (682, MaterialClass::Other),
        (365, MaterialClass::Other),
        (2673, MaterialClass::Metal),
    ];
    for (item, want) in staff {
        assert_eq!(
            art.item_mesh(item, false),
            Some("equipment_weapon_hero_magestaff")
        );
        assert_eq!(class(&art, &db, item), want, "item {item}");
    }
    // The texture is a poor label: 27's metal dagger draws the sword's flame texture, and
    // 31's metal sword draws a texture with no material word at all.
    for (item, mesh) in [
        (27, "equipment_weapon_dagger_flame"),
        (31, "equipment_weapon_hero_sword2"),
    ] {
        assert_eq!(art.item_mesh(item, false), Some(mesh));
    }
}

#[test]
fn four_hundred_and_twenty_one_weapons_carry_the_metals_own_word() {
    let Some(install) = install() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(db) = database(&install) else {
        eprintln!("skipped: no GameData.cff");
        return;
    };
    let table = db.table(2015).expect("chunk 2015");
    let mut rows = 0usize;
    let mut metal = 0usize;
    for r in table.iter() {
        if r.u16("ItemID").is_none() {
            continue;
        }
        rows += 1;
        if matches!(r.u16("WeaponMaterial"), Some(5 | 6)) {
            metal += 1;
        }
    }
    assert_eq!(rows, 721, "the shipped weapon rows");
    assert_eq!(metal, 421, "Metal (417) + MagicMetal (4)");
}

#[test]
fn a_plate_figure_gets_metal_materials_and_a_cloth_figure_does_not() {
    let Some(install) = install() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(db) = database(&install) else {
        eprintln!("skipped: no GameData.cff");
        return;
    };
    let Some(art) = art(&install, &db) else {
        eprintln!("skipped: no paks");
        return;
    };
    // Unit 1077 (Sandor) wears `figure_hero_male_chest_plate_knight_silver` and a
    // `leather_plate` leg mesh; unit 1092 wears leather and cloth.
    let plate = art.recipe(1077).expect("unit 1077's dressing");
    let plate = sf_render::FigureModel::load(&art, &plate).expect("unit 1077's model");
    assert!(
        plate
            .materials
            .iter()
            .any(|m| m.shading.class() == Some(MaterialClass::Metal)),
        "the plate chest is metal"
    );
    let cloth = art.recipe(1092).expect("unit 1092's dressing");
    let cloth = sf_render::FigureModel::load(&art, &cloth).expect("unit 1092's model");
    assert!(
        cloth
            .materials
            .iter()
            .all(|m| m.shading.class().is_none_or(|c| c == MaterialClass::Other)),
        "leather and cloth stay dull"
    );
    // Unit 478's flamberge carries its item's chunk-2015 word.
    let guard = art.recipe(478).expect("unit 478's dressing");
    assert!(guard
        .attachments
        .iter()
        .any(|a| { a.mesh == "equipment_weapon_flamberge" && a.weapon_material == 5 }));
}
