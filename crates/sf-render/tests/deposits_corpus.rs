// SPDX-License-Identifier: GPL-3.0-or-later
//! Greyfell's resource deposits drawn (RENDER-01-15): the 120 deposits whose library rows have no
//! mesh (103 berry bushes, 6 stones, 11 iron veins) are drawn with the resource script's meshes at
//! the step of their amount, every mesh the script names ships, the script's table is the one in
//! `object/object_resource_init.lua`, and a live scene follows the world: a crushed stone draws a
//! smaller rock, a tree cut down disappears. Skips without the install and the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_render::objects::{
    add_objects, map_placements, resource_step, sync_resources, ObjectLibrary, ResourceSync,
    RESOURCE_LOOKS,
};
use sf_render::{Art, Scene};

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

#[test]
fn the_script_s_table_is_the_one_in_the_shipped_lua() {
    let lua = env_path(
        "SPELLFORCE_LUA",
        r"D:\spellforce_reconstruction\game_data\lua_sources",
    )
    .join("object/object_resource_init.lua");
    let Ok(text) = std::fs::read(&lua) else {
        println!("skip: {} absent", lua.display());
        return;
    };
    let text = String::from_utf8_lossy(&text);
    for look in RESOURCE_LOOKS {
        if let Some(base) = look.mesh_base {
            let pattern = format!(
                "meshbase=\"{base}%{}{}d\"",
                if look.digits == 2 { "0" } else { "" },
                look.digits
            );
            assert!(text.contains(&pattern), "{pattern}");
            assert!(
                text.contains(&format!("{pattern}, meshcount={}", look.meshes)),
                "{base}: meshcount {}",
                look.meshes
            );
        }
        if let Some(effect) = look.effect {
            assert!(
                text.contains(&format!("effectname=\"{effect}\"")),
                "{effect}"
            );
        }
    }
    for (name, value) in [
        ("BerryBushMin", "080"),
        ("BerryBushMax", "0ff"),
        ("StonesMin", "100"),
        ("StonesMax", "1FF"),
        ("ManaSpringMin", "500"),
        ("ManaSpringMax", "57f"),
        ("ManaHerbMin", "580"),
        ("ManaHerbMax", "5ff"),
        ("IronMin", "600"),
        ("IronMax", "67f"),
        ("MithrilMin", "680"),
        ("MithrilMax", "6ff"),
        ("FishMin", "700"),
        ("FishMax", "77f"),
        ("WheatMin", "300"),
        ("MushroomMin", "302"),
    ] {
        let line = format!("kGdObjGrp{name} = tonumber(\"{value}\",16)");
        assert!(text.contains(&line), "{line}");
    }
}

#[test]
fn greyfell_s_deposits_are_drawn_by_their_amount() {
    let install = env_path(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_path(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let map = corpus.join("map/campaign/000_Greyfell.map");
    if !install.join("pak").is_dir() || !map.is_file() {
        println!("skip: install or corpus absent");
        return;
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let library = ObjectLibrary::load(&art);
    // Every mesh the script names ships.
    for look in RESOURCE_LOOKS {
        if let Some(base) = look.mesh_base {
            for step in 1..=u32::from(look.meshes) {
                let name = format!("mesh/{base}{step:0width$}.msb", width = look.digits);
                assert!(art.read(&name).is_some(), "{name}");
            }
        }
    }
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.init_rts(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(footprints),
    );
    let placements = map_placements(&doc);
    let mut scene = Scene::empty();
    let mut base = Vec::new();
    let report = add_objects(&world, &art, &library, &placements, &mut scene, &mut base);
    println!("{report:?}");
    assert_eq!(
        report.deposits_drawn, 120,
        "103 berry bushes, 6 stones, 11 iron veins"
    );
    assert_eq!(report.deposits_gone, 0);
    assert_eq!(report.objects_drawn + report.buildings_drawn, 1_611 + 120);
    let steps: std::collections::BTreeSet<String> = scene
        .meshes
        .iter()
        .filter(|m| m.name.contains(" step "))
        .map(|m| m.name.clone())
        .collect();
    println!("deposit drawables: {steps:?}");
    // Stones 300/400 -> steps 4/6; iron 100..400 -> 1, 2, 3, 4, 6; berries 40..100 -> 1..4.
    for want in [
        "object 260 step 4",
        "object 262 step 6",
        "object 1536 step 1",
        "object 1542 step 6",
        "object 131 step 3",
    ] {
        assert!(steps.contains(want), "{want}");
    }

    // The live scene follows the world.
    let mut sync = ResourceSync::default();
    let none = sync_resources(&world, &art, &library, &mut scene, &mut base, &mut sync);
    assert_eq!(none, Default::default(), "nothing changed yet");
    world.rts.objects.take(1110, 100);
    assert_eq!(resource_step(0x106, 300, 0), 4);
    world.rts.objects.take(1122, 80);
    world.cut_down(1122);
    let changes = sync_resources(&world, &art, &library, &mut scene, &mut base, &mut sync);
    assert_eq!((changes.restepped, changes.hidden), (1, 1), "{changes:?}");
    assert!(changes.needs_rebuild());
    let stone = scene
        .nodes
        .iter()
        .find(|n| n.label == "object 262 at 220,294")
        .unwrap();
    assert_eq!(scene.meshes[stone.mesh].name, "object 262 step 4");
    let tree = world_cell_node(&scene, Cell::new(185, 299));
    assert!(base[tree].0[0][0] == 0.0, "the cut tree is hidden");
}

fn world_cell_node(scene: &Scene, cell: Cell) -> usize {
    scene
        .nodes
        .iter()
        .position(|n| {
            sf_render::objects::parse_object_label(&n.label).is_some_and(|(_, c)| c == cell)
        })
        .unwrap()
}
