// SPDX-License-Identifier: GPL-3.0-or-later
//! A worn equipment piece takes the generated normal map beside its colour, and nothing else
//! on a figure does (`RENDER-01-R36-reliefeq59-1`): the Surface relief row Off leaves the model
//! exactly the colour one, High binds only `equipment_*` maps, never a body, a head or a carried
//! good. Skips without the install; the HD half skips when the curated folder holds no
//! equipment normal map. A placed rock takes its map the same way (`RENDER-01-R27-relief205-1`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::devtweak::{set_normal_maps, NormalMaps};
use sf_render::Art;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The row is process-wide: the tests of this file set it one after another.
static ROW: Mutex<()> = Mutex::new(());

fn row_lock() -> MutexGuard<'static, ()> {
    ROW.lock().unwrap_or_else(PoisonError::into_inner)
}

fn install() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The curated game folder the HD equipment maps are read from: the scenario runner's golden
/// folder, else the game's own. `None` skips the HD half (the install alone has no maps).
fn hd_folder() -> Option<PathBuf> {
    for name in ["OPENFORCE_GOLDEN_GAMEDATA", "OPENFORCE_GAMEDATA"] {
        if let Some(dir) = std::env::var_os(name).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(dir));
        }
    }
    None
}

fn art() -> Option<Art> {
    let install = install()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// The row is process-wide (the game's own setting): put it back whatever the test does.
struct Row(NormalMaps);

impl Drop for Row {
    fn drop(&mut self) {
        set_normal_maps(self.0);
    }
}

/// Some armoured units of the first campaign's tables (a soldier, a knight, an orc, a dwarf and
/// the skerg NPCs), tried in order: the first whose worn equipment is in the HD tier is used.
const ARMOURED: [u16; 11] = [537, 542, 559, 575, 1536, 1537, 1538, 1539, 1540, 1542, 1724];

#[test]
fn a_worn_piece_takes_its_normal_map_and_nothing_else_does() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let _lock = row_lock();
    let _row = Row(sf_render::devtweak::normal_maps());
    set_normal_maps(NormalMaps::Off);
    // The HD tier with the generated maps, when the run names one.
    if let Some(dir) = hd_folder() {
        art.set_curated_textures(Some(sf_assets::GamedataDir::at(dir)));
        art.set_hd_textures(true);
    }
    // The first armoured unit whose worn equipment is covered by the HD tier.
    let mut found = None;
    for id in ARMOURED {
        let Some(model) = art.unit_look(id) else {
            continue;
        };
        if model
            .textures
            .iter()
            .any(|t| art.has_normal_texture(&t.name))
        {
            found = Some((id, model));
            break;
        }
    }
    let Some((id, off)) = found else {
        eprintln!("skipped: the HD tier holds no equipment normal map for the sampled units");
        return;
    };
    let covered: Vec<&str> = off
        .textures
        .iter()
        .map(|t| t.name.as_str())
        .filter(|n| art.has_normal_texture(n))
        .collect();
    eprintln!(
        "unit {id} wears {} HD-covered texture(s): {covered:?}",
        covered.len()
    );
    // Off: the colour model. No material asks for a map, no extra texture is held, so the
    // scene drawn from it is exactly the one the colour path made (byte-identical).
    assert!(
        off.materials.iter().all(|m| m.normal_map.is_none()),
        "unit {id} binds a normal map with the row off"
    );
    assert!(
        off.textures
            .iter()
            .all(|t| !t.name.to_ascii_lowercase().ends_with("_n")),
        "unit {id} holds a normal texture with the row off"
    );
    // High: the worn equipment takes its maps...
    set_normal_maps(NormalMaps::High);
    let on = art.unit_look(id).expect("the unit dresses again");
    let mut mapped: Vec<String> = Vec::new();
    for material in &on.materials {
        let (Some(map), Some(colour)) = (material.normal_map, material.texture) else {
            continue;
        };
        let colour = &on.textures[colour].name;
        let normal = &on.textures[map].name;
        // ...and only it: the map sits beside its own colour, and that colour is a worn piece.
        let stem = colour.rsplit_once('.').map_or(colour.as_str(), |(s, _)| s);
        assert_eq!(
            normal,
            &format!("{stem}_n.ktx2"),
            "unit {id}: a map of another texture"
        );
        assert!(
            colour.starts_with("equipment_") && !colour.starts_with("equipment_good_"),
            "unit {id} bound a normal map on a non-equipment texture: {colour}"
        );
        mapped.push(format!("{colour} -> {normal}"));
    }
    assert!(!mapped.is_empty(), "unit {id} took no normal map at High");
    eprintln!("High binds {} map(s): {mapped:?}", mapped.len());
}

/// A neutral 8x8 BC5 map: the container the generator writes.
fn neutral_map() -> Vec<u8> {
    let rgba = [128u8, 128, 0, 255].repeat(64);
    let blocks = sf_image::BlockImage {
        format: sf_image::PixelFormat::Bc5,
        width: 8,
        height: 8,
        levels: vec![sf_image::BlockSurface {
            width: 8,
            height: 8,
            data: sf_assets::bc_encode::encode_bc5(&rgba, 8, 8),
        }],
        alpha: sf_image::AlphaCoverage {
            holes: false,
            opaque: true,
            partial: false,
        },
    };
    sf_image::blocks_to_ktx2(&blocks, 3).unwrap()
}

/// `RENDER-01-R27-relief205-1`: a placed rock binds the map beside its picture with the row on,
/// at the row's strength, and is exactly the colour drawable with the row off.
#[test]
fn a_placed_rock_takes_its_normal_map_and_none_with_the_row_off() {
    use sf_render::objects::{drawable_of, ObjectLibrary, PlacedKind};
    const STEM: &str = "nature_prop_mountain_granite_large1";
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let _lock = row_lock();
    let _row = Row(sf_render::devtweak::normal_maps());
    let library = ObjectLibrary::load(&art);
    let kind = library
        .object_rows()
        .find(|(_, row)| row.meshes.iter().any(|m| m == "nature_prop_granite_large1"))
        .map(|(id, _)| PlacedKind::Object(id))
        .expect("the granite rock's object row");
    let scratch = std::env::temp_dir().join(format!("of-rock-map-{}", std::process::id()));
    let folder = sf_assets::GamedataDir::at(&scratch);
    std::fs::create_dir_all(folder.textures_hd_dir()).unwrap();
    std::fs::write(folder.hd_texture(&format!("{STEM}_n")), neutral_map()).unwrap();
    art.set_curated_textures(Some(folder));
    art.set_hd_textures(true);

    set_normal_maps(NormalMaps::Off);
    let off = drawable_of(&art, &library, kind).expect("the rock").scene;
    assert!(off.materials.iter().all(|m| m.normal_map.is_none()));
    assert!(off
        .textures
        .iter()
        .all(|t| !t.name.contains(&format!("{STEM}_n"))));

    set_normal_maps(NormalMaps::High);
    let on = drawable_of(&art, &library, kind).expect("the rock").scene;
    let bound: Vec<_> = on
        .materials
        .iter()
        .filter_map(|m| Some((&on.textures[m.normal_map?].name, m.normal_strength)))
        .collect();
    assert!(!bound.is_empty(), "the rock took no map");
    for (name, strength) in bound {
        assert!(name.starts_with(STEM), "a map of another texture: {name}");
        assert_eq!(strength, NormalMaps::High.strength());
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
