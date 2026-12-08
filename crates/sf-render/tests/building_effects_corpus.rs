// SPDX-License-Identifier: GPL-3.0-or-later
//! The building effect slots against the install (RENDER-01-37 item 3): the farms' animal
//! bones, the three animal models, the lantern effects in the shipped library, and the slots
//! a standing building's record plays. Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::building_effects::{self, AnimalKind};
use sf_render::objects::ObjectLibrary;
use sf_render::Art;
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// The cattle farm (kind 6) has five lantern bones and four animal bones, the swine farm
/// (48) one smoke bone and four animal bones, the boar breeding (66) three animal bones and
/// the dark elf's breeder (93) three (`bones` reads them where `AddAttachments` 0x008BEBC0
/// puts them).
#[test]
fn the_farms_carry_the_effect_bones_the_pass_plays() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let library = ObjectLibrary::load(&art);
    let bones = |kind: u8| -> building_effects::Bones {
        let stems = library.building(kind).unwrap().meshes.clone();
        building_effects::bones(&art, &stems)
    };
    let cattle = bones(6);
    assert_eq!(cattle.animal.len(), 4, "cattle farm animal bones");
    assert!(!cattle.light.is_empty(), "cattle farm lanterns");
    let swine = bones(48);
    assert_eq!(swine.animal.len(), 4, "swine farm animal bones");
    assert!(!swine.smoke.is_empty(), "swine farm chimney");
    assert_eq!(bones(66).animal.len(), 3, "boar breeding animal bones");
    assert_eq!(bones(93).animal.len(), 3, "dark elf breeder animal bones");
    // A plain hut has lanterns but no animals.
    let hut = bones(4);
    assert!(!hut.light.is_empty());
    assert!(hut.animal.is_empty());
}

/// liannonfx-r69 (DESTRUCT-01 12, 0x0089D5D0): the fall's `Destroy` stands at the centre of the
/// body's box. Liannon's hut (kind 115, `worlditem_hut_small`) has six `destroy` bones and a
/// body box whose centre lies off the mesh origin and above the ground; the base had no centre
/// (the smoke stood at the anchor cell).
#[test]
fn the_huts_body_box_centre_is_where_its_fall_smoke_stands() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let library = ObjectLibrary::load(&art);
    let stems = library.building(115).unwrap().meshes.clone();
    let hut = building_effects::bones(&art, &stems);
    eprintln!(
        "hut centre {:?}, destroy bones {}",
        hut.centre,
        hut.destroy.len()
    );
    assert_eq!(hut.destroy.len(), 6, "the hut's destroy bones");
    let c = hut.centre.expect("the hut's body box");
    assert!(c[2] > 0.5, "the box centre is above the ground: {c:?}");
}

/// liannonfx-r69 (DESTRUCT-01 12): Liannon's hut (`worlditem_hut_small`) is a few big parts, so
/// its collapse cuts them until no piece holds a quarter of the triangles. The r60 rule left it
/// whole parts (cuts 0) - the owner's "destruction missing completely": three or four slabs.
#[test]
fn the_liannon_hut_breaks_into_more_than_a_few_slabs() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let bytes = art.read("mesh/worlditem_hut_small.msb").unwrap();
    let doc = sf_assets::MsbDocument::parse(&bytes).unwrap();
    let (mesh, _) = sf_render::scene::Mesh::from_msb(&doc, "worlditem_hut_small".to_string(), None);
    let table = sf_render::collapse::pieces::extract(&mesh, 7).unwrap();
    eprintln!(
        "hut: {} pieces, {} cuts, {} triangles",
        table.piece_centroids.len(),
        table.cuts,
        mesh.indices.len() / 3
    );
    assert!(table.cuts >= 2, "cuts {}", table.cuts);
    assert!(table.piece_centroids.len() >= 6);
}

/// The three animal models load and pose (the cow on its own idle, the pig on the wildboar's).
#[test]
fn the_farm_animal_models_load_and_pose() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    for kind in [AnimalKind::Cow, AnimalKind::Pig, AnimalKind::Boar] {
        let (mesh, clip, range) = kind.files();
        let Some(model) = sf_render::monument::BannerModel::load_clip(&art, mesh, clip, range)
        else {
            panic!("the {kind:?} model does not load ({mesh} + {clip})");
        };
        let posed = model.pose(range / 2.0);
        assert!(!posed.is_empty());
        assert!(posed
            .iter()
            .all(|v| v.position.iter().all(|p| p.is_finite())));
    }
}

/// The shipped library registers the lantern effects and the animal effects the pass plays.
#[test]
fn the_library_knows_the_slots_effects() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = sf_render::effects::EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    for name in [
        "BuildingLightHuman",
        "BuildingLightDwarf",
        "BuildingLightElf",
        "BuildingLightTroll",
        "BuildingLightOrc",
        "BuildingLightDarkelf",
        "PlasmaSmoke",
    ] {
        assert!(lib.named(name).is_some(), "the library has no {name}");
    }
}

/// A standing human farm plays its lanterns (day power 0, night power 1) and, working, its
/// chimney smoke — [`building_effects::scene_effects`].
#[test]
fn a_standing_farm_plays_lights_smoke_and_nothing_burnt() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let library = ObjectLibrary::load(&art);
    let mut world = sf_game::World::new(
        sf_game::MapGrid::flat(64),
        sf_game::JobTable::from_millis(&[]),
    );
    world.rts.records.insert(
        7,
        sf_game::rts::construction::BuildingRecord {
            cell: sf_game::Cell::new(10, 10),
            owner: 1,
            kind: 6,
            race: 1,
            flags: sf_game::rts::construction::building_flags::COMPLETE
                | sf_game::rts::construction::building_flags::STANDING,
            health: 100,
            angle: 0,
            // A manned farm is "occupied": its lanterns follow the day clock.
            workers: 1,
            ..Default::default()
        },
    );
    let stems = library.building(6).unwrap().meshes.clone();
    let bones = building_effects::bones(&art, &stems);
    let mut bones_of = std::collections::BTreeMap::new();
    bones_of.insert(6u8, bones.clone());

    // Night: every lantern bone lit (power 1).
    let night = building_effects::scene_effects(&world, &bones_of, 0.0, &Default::default());
    let lights: Vec<_> = night
        .iter()
        .filter(|e| e.effect == "BuildingLightHuman")
        .collect();
    assert_eq!(lights.len(), bones.light.len());
    assert!(lights.iter().all(|e| e.power == 1.0));
    // Day: the day lantern (power 0).
    let day = building_effects::scene_effects(&world, &bones_of, 0.5, &Default::default());
    let lights: Vec<_> = day
        .iter()
        .filter(|e| e.effect == "BuildingLightHuman")
        .collect();
    assert!(lights.iter().all(|e| e.power == 0.0));
    // Not working: no smoke.
    assert!(night.iter().all(|e| e.effect != "PlasmaSmoke"));
    // Working: one smoke instance per chimney bone.
    world.rts.records.get_mut(&7).unwrap().flags |=
        sf_game::rts::construction::building_flags::WORKING;
    let working = building_effects::scene_effects(&world, &bones_of, 0.0, &Default::default());
    let smoke: Vec<_> = working
        .iter()
        .filter(|e| e.effect == "PlasmaSmoke")
        .collect();
    assert_eq!(smoke.len(), bones.smoke.len());
    // The keys distinguish the instances.
    let mut keys: Vec<u32> = working.iter().map(|e| e.key).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), working.len());
}

/// DOC-11: a burning building keeps burning while it sinks. Once the building fell under attack
/// (health 0, `rts.falling` holds its teardown tick), the flame is still the draw's slot 0 - the
/// damage percent is 100, so it burns at power 1 - and its bone frames drop with the body the
/// same sink shifts (0x0089D4B0's `height * (1 - fraction)`).
#[test]
fn a_fallen_building_keeps_burning_while_it_sinks() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let library = ObjectLibrary::load(&art);
    let mut world = sf_game::World::new(
        sf_game::MapGrid::flat(64),
        sf_game::JobTable::from_millis(&[]),
    );
    world.rts.records.insert(
        7,
        sf_game::rts::construction::BuildingRecord {
            cell: sf_game::Cell::new(10, 10),
            owner: sf_game::buildings::NO_OWNER,
            kind: 6,
            race: 1,
            flags: sf_game::rts::construction::building_flags::COMPLETE
                | sf_game::rts::construction::building_flags::STANDING,
            health: 0,
            angle: 0,
            workers: 0,
            ..Default::default()
        },
    );
    let stems = library.building(6).unwrap().meshes.clone();
    let bones = building_effects::bones(&art, &stems);
    let mut bones_of = std::collections::BTreeMap::new();
    bones_of.insert(6u8, bones.clone());
    // Standing alone it does not burn (no health left, no fall): nothing draws it.
    let still = building_effects::scene_effects(&world, &bones_of, 0.0, &Default::default());
    assert!(still.iter().all(|e| e.effect != "BuildingFire"));
    // In the fall it burns: one flame per `destroy` bone at power 1.
    let mut falling = std::collections::BTreeMap::new();
    falling.insert(7u16, 1.5_f32);
    let burn = building_effects::scene_effects(&world, &bones_of, 0.0, &falling);
    let flames: Vec<_> = burn.iter().filter(|e| e.effect == "BuildingFire").collect();
    assert_eq!(flames.len(), bones.destroy.len().min(16));
    assert!(flames.iter().all(|e| e.power == 1.0));
    // The flame's frame is the standing one, dropped by the body's sink.
    let mut level = std::collections::BTreeMap::new();
    level.insert(7u16, 0.0_f32);
    let undropped = building_effects::scene_effects(&world, &bones_of, 0.0, &level);
    let drops: Vec<f32> = burn
        .iter()
        .filter(|e| e.effect == "BuildingFire")
        .zip(undropped.iter().filter(|e| e.effect == "BuildingFire"))
        .map(|(sunk, standing)| standing.frame.pos[2] - sunk.frame.pos[2])
        .collect();
    assert!(
        drops.iter().all(|d| (*d - 1.5).abs() < 1e-3),
        "every flame drops by the body's sink: {drops:?}"
    );
}

/// The building sub-object effects (`object_building_init.lua`'s `AttachEffect` rows,
/// RENDER-01-40): every row resolves in the shipped library, the temple's effect is the
/// temple's own crystal mesh, and the crystals turn about the vertical once a second while
/// staying at their offset in the building's frame.
#[test]
fn the_buildings_attach_their_script_effects() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = sf_render::effects::EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let effects = building_effects::sub_object_effects(&lib);
    let kinds: Vec<u8> = effects.keys().copied().collect();
    assert_eq!(kinds, vec![17, 148, 153, 165, 166], "the five rows");

    let meshes_of = |kind: u8, now: f32| -> Vec<String> {
        let e = effects.get(&kind).unwrap().first().copied().unwrap();
        let at = sf_render::building_effects::building_effect_frame(
            &empty_world(),
            kind,
            sf_game::Cell::new(6, 6),
            0,
        );
        let inst = sf_render::effects::EffectInstance {
            object: e.effect,
            key: 1,
            begin: 0.0,
            end: 0.0,
            power: 1.0,
            alpha: 1.0,
            kind: 0,
            line: 0,
            target: sf_render::effects::Placement::Point(at),
            source: None,
        };
        let mut out = sf_render::effects::Emitted::default();
        sf_render::effects::evaluate(&lib, &inst, now, &|_, _| 0.0, &mut out);
        out.draws
            .iter()
            .map(|d| match d {
                sf_render::effects::Draw::Mesh { mesh, .. }
                | sf_render::effects::Draw::Billboard { mesh, .. }
                | sf_render::effects::Draw::Decal { mesh, .. } => (*mesh).to_string(),
            })
            .collect()
    };
    // The temple's effect is the crystal the temple's own row does not carry
    // (`sql_building` 17: body, decal, scaffold) - the effect supplies it.
    let temple = meshes_of(17, 0.0);
    assert!(
        temple
            .iter()
            .any(|m| m == "building_human_temple_of_light_crystal"),
        "the temple draws its crystal: {temple:?}"
    );
    // The Soulforger's two crystals are the two world items.
    let black = meshes_of(166, 0.0);
    let green = meshes_of(165, 0.0);
    assert!(
        black
            .iter()
            .any(|m| m == "worlditem_soulforger_crystal_black"),
        "{black:?}"
    );
    assert!(
        green
            .iter()
            .any(|m| m == "worlditem_soulforger_crystal_green"),
        "{green:?}"
    );
    // The undead spawns carry the fog (a billboard cloud, no mesh).
    assert!(!meshes_of(153, 0.0).is_empty(), "the grave's fog draws");
    assert!(!meshes_of(148, 0.0).is_empty(), "the crypt's fog draws");
}

/// The temple's crystal turns: a quarter of its one-second loop turns it 90 degrees about the
/// vertical, and it stays 2 up and 2.5 along -y in the building's frame (the effect's own
/// `Translation{min={0,-2.5,2}}`).
#[test]
fn the_temples_crystal_turns_once_a_second() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = sf_render::effects::EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let object = lib.named("Temple").expect("the temple's effect");
    let world = empty_world();
    let base =
        sf_render::building_effects::building_effect_frame(&world, 17, sf_game::Cell::new(6, 6), 0);
    let frame_at = |now: f32| -> sf_render::effects::movie::Frame {
        let inst = sf_render::effects::EffectInstance {
            object,
            key: 1,
            begin: 0.0,
            end: 0.0,
            power: 1.0,
            alpha: 1.0,
            kind: 0,
            line: 0,
            target: sf_render::effects::Placement::Point(base),
            source: None,
        };
        let mut out = sf_render::effects::Emitted::default();
        sf_render::effects::evaluate(&lib, &inst, now, &|_, _| 0.0, &mut out);
        out.draws
            .iter()
            .find_map(|d| match d {
                sf_render::effects::Draw::Mesh { frame, mesh, .. }
                    if *mesh == "building_human_temple_of_light_crystal" =>
                {
                    Some(*frame)
                }
                _ => None,
            })
            .expect("the crystal's frame")
    };
    let a = frame_at(0.0);
    let b = frame_at(0.25);
    eprintln!(
        "crystal at {:?}/{:?}, x axes {:?}/{:?}",
        a.pos, b.pos, a.rows[0], b.rows[0]
    );
    // The offset, in the building's frame: two up and 2.5 along -y.
    let want = base.point([0.0, -2.5, 2.0]);
    for (got, want) in a.pos.iter().zip(want) {
        assert!(
            (got - want).abs() < 1e-3,
            "crystal at {:?}, want {want:?}",
            a.pos
        );
    }
    assert!((b.pos[0] - a.pos[0]).abs() < 1e-3 && (b.pos[2] - a.pos[2]).abs() < 1e-3);
    // A quarter turn about the vertical: the x axis turned by 90 degrees (either way; the
    // data's `direction=-1` picks the far way round).
    let x0 = [a.rows[0][0], a.rows[0][1]];
    let x1 = [b.rows[0][0], b.rows[0][1]];
    let dot = (x0[0] * x1[0] + x0[1] * x1[1]) / (hypot(x0) * hypot(x1));
    assert!(dot.abs() < 1e-2, "x turned by 90 degrees: cos {dot}");
}

fn hypot(v: [f32; 2]) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

fn empty_world() -> sf_game::World {
    sf_game::World::new(
        sf_game::MapGrid::flat(16),
        sf_game::JobTable::from_millis(&[]),
    )
}

/// Where the temple's crystal stands: the crystal mesh is authored at the building's origin (a
/// 1.65-unit crystal), and the effect's own offset (2 up, 2.5 along -y) must keep it inside the
/// temple's footprint and over its floor - a sign error would sink it into the hall or lift it
/// off the roof.
#[test]
fn the_temples_crystal_stands_at_the_crown() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let bounds = |stem: &str| -> ([f32; 3], [f32; 3]) {
        let bytes = art.read(&format!("mesh/{stem}.msb")).unwrap();
        let doc = sf_assets::MsbDocument::parse(&bytes).unwrap();
        let (mesh, _) = sf_render::scene::Mesh::from_msb(&doc, stem.to_string(), None);
        let (lo, hi) = mesh.bounds().expect("bounds");
        ([lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z])
    };
    let body = bounds("building_human_temple_of_light");
    let crystal = bounds("building_human_temple_of_light_crystal");
    eprintln!("temple body {body:?}, crystal {crystal:?}");
    let offset = [0.0, -2.5, 2.0];
    // Game axes: x, y across, z up. The crystal's centre plus the offset inside the body's box.
    let centre = [
        (crystal.0[0] + crystal.1[0]) * 0.5 + offset[0],
        (crystal.0[1] + crystal.1[1]) * 0.5 + offset[1],
        (crystal.0[2] + crystal.1[2]) * 0.5 + offset[2],
    ];
    for (c, lo, hi) in centre
        .iter()
        .zip([body.0[0], body.0[1], body.0[2]].iter())
        .zip([body.1[0], body.1[1], body.1[2]].iter())
        .map(|((c, lo), hi)| (c, lo, hi))
    {
        assert!(
            c >= lo && c <= hi,
            "crystal centre {c} outside the temple's {lo}..{hi}"
        );
    }
    // Off the floor: the temple's floor plate reaches to z 0, the crystal hovers over it.
    let height = (crystal.0[2] + crystal.1[2]) * 0.5 + offset[2];
    assert!(
        height > 1.0,
        "the crystal hovers over the floor: z {height}"
    );
    // The Soulforger fountains' crystals are authored at the fountain's mouth and the effect's
    // own `Translation{min={0,0,2}}` floats them 2 over it - never sunk into the basin.
    let fountain = bounds("worlditem_soulforger_fountain");
    for stem in [
        "worlditem_soulforger_crystal_black",
        "worlditem_soulforger_crystal_green",
    ] {
        let crystal = bounds(stem);
        let height = (crystal.0[2] + crystal.1[2]) * 0.5 + 2.0;
        eprintln!("{stem} {crystal:?}, fountain {fountain:?}, floats at {height}");
        assert!(
            height > fountain.1[2],
            "{stem} floats over the fountain's mouth: {height} against {:?}",
            fountain.1[2]
        );
    }
}

/// The inventory: which building kinds ship a moving part (`FindBones(mesh) and FindAnim(mesh)`
/// in `object_building_init.lua`, the `<mesh>.bob` + `<mesh>.bor` pair this build poses), and
/// which carry a script sub-object. Printed for the spec's table (RENDER-01-31/-40).
#[test]
fn the_catalogue_of_moving_parts_and_sub_objects() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let library = ObjectLibrary::load(&art);
    let mut moving: Vec<u8> = Vec::new();
    let mut kinds = 0usize;
    for id in 0..=u8::MAX {
        if library.building(id).is_none() {
            continue;
        }
        kinds += 1;
        if library.building_anim(id).is_some() {
            moving.push(id);
        }
    }
    eprintln!("{kinds} building kinds, moving parts: {moving:?}");
    for id in &moving {
        let stems = library.building_anim(*id).unwrap();
        let binds = sf_render::figure_model::FigureModel::load_object(&art, stems).is_some();
        eprintln!("kind {id}: {stems:?} binds={binds}");
    }
    // The four the clips were wired for (r47/r48): the sawmill's saw, the foodstore's crane,
    // the elf's snowy sawmill, the smelting ramp.
    for kind in [5u8, 8, 55, 63] {
        assert!(
            library.building_anim(kind).is_some(),
            "kind {kind} ships a moving part"
        );
        assert!(
            sf_render::figure_model::FigureModel::load_object(
                &art,
                library.building_anim(kind).unwrap()
            )
            .is_some(),
            "kind {kind}'s moving part binds"
        );
    }
    assert!(kinds > 100, "the catalogue's building rows: {kinds}");
    let lib = sf_render::effects::EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let sub = building_effects::sub_object_effects(&lib);
    eprintln!("sub-object rows: {:?}", sub.keys().collect::<Vec<_>>());
    assert_eq!(sub.len(), 5);
}

/// The crystal's clearance: the temple's own triangles stay a crystal's width away from it, so
/// the effect is not buried in the mesh (the offset in the script is the whole placement).
#[test]
fn the_temples_crystal_stands_in_the_open() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let bytes = art.read("mesh/building_human_temple_of_light.msb").unwrap();
    let doc = sf_assets::MsbDocument::parse(&bytes).unwrap();
    let (mesh, _) = sf_render::scene::Mesh::from_msb(&doc, "building_human_temple_of_light", None);
    // The crystal's centre in the temple's mesh space: the effect's Translation (game axes).
    let centre = [0.0_f32, -2.5, 2.0];
    let mut nearest = f32::INFINITY;
    let mut nearest_at = [0.0f32; 3];
    let mut above = f32::INFINITY;
    for tri in mesh.indices.chunks(3) {
        let p: Vec<[f32; 3]> = tri
            .iter()
            .filter_map(|i| mesh.vertices.get(*i as usize).map(|v| v.position))
            .collect();
        if p.len() != 3 {
            continue;
        }
        let c = [
            (p[0][0] + p[1][0] + p[2][0]) / 3.0,
            (p[0][1] + p[1][1] + p[2][1]) / 3.0,
            (p[0][2] + p[1][2] + p[2][2]) / 3.0,
        ];
        let d =
            ((c[0] - centre[0]).powi(2) + (c[1] - centre[1]).powi(2) + (c[2] - centre[2]).powi(2))
                .sqrt();
        if d < nearest {
            nearest = d;
            nearest_at = c;
        }
        // A triangle right above the crystal with its plane crossing the column.
        let in_column = p
            .iter()
            .all(|q| (q[0] - centre[0]).abs() < 1.2 && (q[1] - centre[1]).abs() < 1.2);
        if in_column && c[2] > centre[2] {
            above = above.min(c[2] - centre[2]);
        }
    }
    eprintln!("nearest temple triangle {nearest} at {nearest_at:?}, roof above {above}");
    assert!(
        nearest > 0.85,
        "the crystal's own half-height (0.83) fits the clearance: nearest triangle {nearest} at {nearest_at:?}"
    );
}

/// lights31 (FX-01-4, owner 2026-12-06): "the lamp is drawn, but the light it casts on the ground
/// and surroundings is missing". The building effect pass plays `BuildingLight<Race>` (power 1)
/// at every `light ..` bone of a lit, occupied building; the effect's `LightMovie` is the light,
/// and its colour and reach are the data's (`object_effect_lantern.lua`): human 0.7/0.4/0 at 3.1,
/// dwarf 0.7/0.4/0.7 at 1.4, elf 0.5/0.5/0.6 at 1.4, orc and troll 0.8/0.5/0.2 at 1.7 x the
/// frame, dark elf 0.5/0.2/0.2 at 1.4. Every one of the six races' lit headquarter lanterns emits
/// that light, so a lantern that lights nothing is the effect's, not the data's.
#[test]
fn every_races_lit_lantern_produces_its_environment_light() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = sf_render::effects::EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let library = ObjectLibrary::load(&art);
    // (kind, engine race, the lantern's data colour): one large headquarters per race.
    let rows: [(u8, u8, [f32; 3]); 6] = [
        (3, 1, [0.7, 0.4, 0.0]),
        (43, 2, [0.7, 0.4, 0.7]),
        (22, 3, [0.5, 0.5, 0.6]),
        (76, 4, [0.8, 0.5, 0.2]),
        (60, 5, [0.8, 0.5, 0.2]),
        (87, 6, [0.5, 0.2, 0.2]),
    ];
    let mut world = sf_game::World::new(
        sf_game::MapGrid::flat(64),
        sf_game::JobTable::from_millis(&[]),
    );
    let mut bones_of = std::collections::BTreeMap::new();
    for (n, (kind, race, _)) in rows.iter().enumerate() {
        let stems = library.building(*kind).unwrap().meshes.clone();
        let bones = building_effects::bones(&art, &stems);
        assert!(
            !bones.light.is_empty(),
            "kind {kind} (race {race}) ships lantern bones"
        );
        bones_of.insert(*kind, bones);
        world.rts.records.insert(
            u16::try_from(n).unwrap() + 1,
            sf_game::rts::construction::BuildingRecord {
                cell: sf_game::Cell::new(10 + 8 * u16::try_from(n).unwrap(), 10),
                owner: 1,
                kind: *kind,
                race: *race,
                flags: sf_game::rts::construction::building_flags::COMPLETE
                    | sf_game::rts::construction::building_flags::STANDING,
                health: 100,
                angle: 0,
                workers: 1,
                ..Default::default()
            },
        );
    }
    // Night: every lantern burns at power 1.
    let effects = building_effects::scene_effects(&world, &bones_of, 0.0, &Default::default());
    let floor = |_: f32, _: f32| 0.0;
    for (kind, race, colour) in rows {
        let name = building_effects::light_effect(race).expect("a registered lantern");
        let object = lib.named(name).expect("the lantern effect resolves");
        let lit: Vec<_> = effects
            .iter()
            .filter(|e| e.effect == name && e.power == 1.0)
            .collect();
        assert_eq!(
            lit.len(),
            bones_of.get(&kind).map_or(0, |b| b.light.len()),
            "{name}: one lit instance per `light` bone"
        );
        for e in lit {
            let inst = sf_render::effects::EffectInstance {
                object,
                key: e.key,
                begin: 0.0,
                end: 0.0,
                power: e.power,
                alpha: 1.0,
                kind: 0,
                line: 0,
                target: sf_render::effects::Placement::Point(e.frame),
                source: None,
            };
            let mut out = sf_render::effects::Emitted {
                world_light: true,
                ..Default::default()
            };
            sf_render::effects::evaluate(&lib, &inst, 1.0, &floor, &mut out);
            assert!(
                !out.lights.is_empty(),
                "{name} at a lit bone cast no light: {} draws",
                out.draws.len()
            );
            let light = out.lights[0];
            assert!(
                light.colour[3] >= 1.0,
                "{name}: the light keeps its ground-stamp band (alpha {}), not a fade",
                light.colour[3]
            );
            for (c, want) in light.colour.iter().zip(colour) {
                assert!(
                    (c - want).abs() < 1e-3,
                    "{name}: the data's colour, want {colour:?}, got {:?}",
                    light.colour
                );
            }
            // The data's reach: `LightMovie` size; a flickering lamp nests a second scale of
            // size +- deviation under it (RENDER-02-16), the orc and troll lamp's 1.7 x 1.6..1.8.
            let (size, deviation) = match race {
                1 => (3.1, 0.0),
                4 | 5 => (1.7, 0.1),
                _ => (1.4, 0.0),
            };
            let (want, spread) = if deviation > 0.0 {
                (size * size, size * deviation)
            } else {
                (size, 0.0)
            };
            assert!(
                (light.range - want).abs() <= spread + 1e-3,
                "{name}: reach {} for the data's {want} +- {spread}",
                light.range
            );
            // `NewMovie(2)`: the lit lamp submits its light twice and the frame's light list
            // keeps both (EFFECT-01-05), in one slot where the two are the same.
            let [x, y, z] = light.pos;
            let camera = sf_render::Camera::look_at(
                sf_render::math::Vec3::new(x, z + 20.0, y - 10.0),
                sf_render::math::Vec3::new(x, z, y),
                sf_render::math::Vec3::Y,
            );
            let batch = sf_render::effects::EffectBatch::build(
                &sf_render::effects::EffectArt::default(),
                std::slice::from_ref(&out),
                &camera,
                1.0,
            );
            let draws: u32 = batch.lights.iter().map(|l| l.draws).sum();
            assert_eq!(draws, 2, "{name}: {:?}", batch.lights);
            if deviation == 0.0 {
                assert_eq!(batch.lights.len(), 1, "{name}: {:?}", batch.lights);
            }
        }
    }
}

/// FX-01-R33-elflight33-1: the lantern table behind the elf rule, measured from the install -
/// per race the data's colour and reach, the lanterns per building and the Modern ground light
/// on level ground (`natural_falloff` x the up normal, both draws, saturating at 1 a channel,
/// integrated as luminance over the ground), before and after the rule's boost (the night
/// emission, which scales every race alike, left out).
#[test]
fn the_lantern_table_behind_the_elf_rule() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = sf_render::effects::EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let library = ObjectLibrary::load(&art);
    let floor = |_: f32, _: f32| 0.0;
    // One building's lights: (x, y, height, reach, colour x draws), as the world places them.
    type Lamp = ([f32; 3], f32, [f32; 3]);
    let lamps = |kind: u8, race: u8, bones: &building_effects::Bones| -> Vec<Lamp> {
        let mut world = sf_game::World::new(
            sf_game::MapGrid::flat(64),
            sf_game::JobTable::from_millis(&[]),
        );
        world.rts.records.insert(
            1,
            sf_game::rts::construction::BuildingRecord {
                cell: sf_game::Cell::new(30, 30),
                owner: 1,
                kind,
                race,
                flags: sf_game::rts::construction::building_flags::COMPLETE
                    | sf_game::rts::construction::building_flags::STANDING,
                health: 100,
                angle: 0,
                workers: 1,
                ..Default::default()
            },
        );
        let bones_of = std::iter::once((kind, bones.clone())).collect();
        let name = building_effects::light_effect(race).unwrap();
        let object = lib.named(name).unwrap();
        let mut out = Vec::new();
        for e in building_effects::scene_effects(&world, &bones_of, 0.0, &Default::default())
            .iter()
            .filter(|e| e.effect == name && e.power == 1.0)
        {
            let inst = sf_render::effects::EffectInstance {
                object,
                key: e.key,
                begin: 0.0,
                end: 0.0,
                power: e.power,
                alpha: 1.0,
                kind: 0,
                line: 0,
                target: sf_render::effects::Placement::Point(e.frame),
                source: None,
            };
            let mut emitted = sf_render::effects::Emitted {
                world_light: true,
                ..Default::default()
            };
            sf_render::effects::evaluate(&lib, &inst, 1.0, &floor, &mut emitted);
            for l in &emitted.lights {
                out.push((l.pos, l.range, [l.colour[0], l.colour[1], l.colour[2]]));
            }
        }
        out
    };
    // The lit ground of one building: (light = luminance x area, area over luminance 0.05).
    let ground = |lamps: &[Lamp], bright: f32| -> (f32, f32) {
        if lamps.is_empty() {
            return (0.0, 0.0);
        }
        let scale = 2.2;
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for (p, range, _) in lamps {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i] - range * scale);
                hi[i] = hi[i].max(p[i] + range * scale);
            }
        }
        let step = 0.2;
        let (mut light, mut area) = (0.0f32, 0.0f32);
        let mut y = lo[1];
        while y < hi[1] {
            let mut x = lo[0];
            while x < hi[0] {
                let mut sum = [0.0f32; 3];
                for (p, range, colour) in lamps {
                    let reach = range * scale;
                    let d = ((p[0] - x).powi(2) + (p[1] - y).powi(2) + p[2].powi(2)).sqrt();
                    if d >= reach || p[2] <= 0.0 {
                        continue;
                    }
                    let t = (d / reach).powi(4);
                    let core = 0.2 * reach;
                    let fall = 2.6 / (1.0 + d * d / (core * core)) * (1.0 - t) * (1.0 - t);
                    for i in 0..3 {
                        sum[i] += colour[i] * bright * fall * (p[2] / d.max(1e-3));
                    }
                }
                let lum = sf_render::math::luminance(sum.map(|c| c.min(1.0)));
                light += lum * step * step;
                if lum > 0.05 {
                    area += step * step;
                }
                x += step;
            }
            y += step;
        }
        (light, area)
    };
    let races = [
        (1u8, 3u8, "human"),
        (2, 43, "dwarf"),
        (3, 22, "elf"),
        (4, 76, "troll"),
        (5, 60, "orc"),
        (6, 87, "darkelf"),
    ];
    eprintln!(
        "race | colour | lum | reach data | Modern | HQ lamps (height) | lamps/building | \
         HQ light/area before -> after | mean light/area before -> after"
    );
    for (race, hq, stem) in races {
        let bones = |kind: u8| {
            library
                .building(kind)
                .map(|b| building_effects::bones(&art, &b.meshes))
        };
        let hq_lamps = lamps(hq, race, &bones(hq).unwrap());
        let n = hq_lamps.len() as f32;
        let (_, _, one) = hq_lamps[0];
        let reach = hq_lamps.iter().map(|l| l.1).sum::<f32>() / n;
        let height = hq_lamps.iter().map(|l| l.0[2]).sum::<f32>() / n;
        let boost =
            building_effects::modern_lantern_boost(building_effects::light_effect(race).unwrap())
                .unwrap_or(1.0);
        // Every building mesh set of the race that has lantern bones.
        let marker = format!("building_{stem}_");
        let (mut count, mut lanterns) = (0u32, 0usize);
        let (mut before, mut after) = ((0.0, 0.0), (0.0, 0.0));
        for kind in 1..=u8::MAX {
            let Some(b) = library.building(kind) else {
                continue;
            };
            if !b
                .meshes
                .iter()
                .any(|m| m.to_ascii_lowercase().contains(&marker))
            {
                continue;
            }
            let found = bones(kind).unwrap();
            if found.light.is_empty() {
                continue;
            }
            let l = lamps(kind, race, &found);
            if l.is_empty() {
                continue;
            }
            count += 1;
            lanterns += found.light.len();
            let b = ground(&l, 1.0);
            let a = ground(&l, boost);
            before = (before.0 + b.0, before.1 + b.1);
            after = (after.0 + a.0, after.1 + a.1);
        }
        let k = count.max(1) as f32;
        let hq_before = ground(&hq_lamps, 1.0);
        let hq_after = ground(&hq_lamps, boost);
        eprintln!(
            "{stem} | {one:?} | {:.3} | {reach:.2} | {:.2} | {} ({height:.2}) | {:.1} over {count} | \
             {:.1}/{:.0} -> {:.1}/{:.0} | {:.1}/{:.0} -> {:.1}/{:.0}",
            sf_render::math::luminance(one),
            reach * 2.2,
            hq_lamps.len() / 2,
            lanterns as f32 / k,
            hq_before.0,
            hq_before.1,
            hq_after.0,
            hq_after.1,
            before.0 / k,
            before.1 / k,
            after.0 / k,
            after.1 / k,
        );
        assert!(count > 0, "{stem}: no building with lanterns");
    }
}
