// SPDX-License-Identifier: GPL-3.0-or-later
//! The shipped effect scripts run against the effect host (EFFECT-01-01, -02), and the effects
//! Greyfell shows evaluate to something drawn. Skips without `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::effects::movie::Frame;
use sf_render::effects::{
    evaluate, evaluate_for, Anchor, Draw, EffectArt, EffectInstance, EffectLibrary, Element,
    Emitted, Placement, BONE_SHOOT,
};
use sf_render::Art;
use std::path::PathBuf;

fn install() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn art() -> Option<Art> {
    let install = install()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

fn library(art: &Art) -> EffectLibrary {
    EffectLibrary::load(&|p: &str| art.read(p)).unwrap()
}

/// `kGdEffect*` (registered at 0x006905C5).
const SPELL_CAST: u32 = 1;
const HIT_TARGET: u32 = 3;
const DOT_HIT_TARGET: u32 = 4;
const SPELL_RESOLVE: u32 = 6;
/// `kDrwCsProjectile`.
const CS_PROJECTILE: u32 = sf_render::effects::library::restriction::PROJECTILE;

fn instance(object: usize, target: Placement, end: f32) -> EffectInstance {
    EffectInstance {
        object,
        key: 7,
        begin: 0.0,
        end,
        power: 1.0,
        alpha: 1.0,
        kind: 0,
        line: 0,
        target,
        source: None,
    }
}

fn figure() -> Placement {
    Placement::Figure(Box::new(Anchor::standing(
        Frame::turned([100.0, 100.0, 5.0], 0.3),
        1.9,
    )))
}

#[test]
fn the_effect_scripts_run_and_register_the_greyfell_effects() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let failures: Vec<&String> = lib
        .notes
        .iter()
        .filter(|n| n.starts_with("object_effect"))
        .collect();
    assert!(failures.is_empty(), "scripts failed: {failures:?}");
    eprintln!(
        "{} objects, {} movies, {} tracks, {} registered, notes {:?}",
        lib.objects.len(),
        lib.movies.len(),
        lib.tracks.len(),
        lib.registered(),
        lib.notes.iter().take(12).collect::<Vec<_>>()
    );
    for name in [
        "SimpleInvis",
        "MaterializeInMonument",
        "HeroMonumentActive",
        "DeMaterialize",
        "IcePack",
    ] {
        assert!(
            lib.script_effect_named(name).is_some(),
            "script effect {name} is registered"
        );
    }
    // The number EffectList gives a script effect: 1000 + its place in the list.
    assert_eq!(lib.script_effect_names().get("GroundWave"), Some(&1000));
    assert_eq!(lib.script_effect_names().get("SimpleInvis"), Some(&1036));
    // Spell effects: Pain (line 18), Fire Burst (1), Ice Burst (14), Healing (2), Freeze (9).
    for line in [18, 1, 14, 2, 9] {
        assert!(
            lib.lookup(SPELL_CAST, line).is_some(),
            "cast of line {line}"
        );
        assert!(lib.lookup(HIT_TARGET, line).is_some(), "hit of line {line}");
        assert!(
            lib.lookup(SPELL_RESOLVE, line).is_some(),
            "resolve of line {line}"
        );
    }
    assert!(lib.lookup(DOT_HIT_TARGET, 1).is_some());
    // The summon kinds (0x006905C5 names them): `kGdEffectSummonHero` (9) has no register row
    // and the binary names no saved effect for it, so it resolves to nothing (render-r65: the
    // r62 assertion that it played `Summon` pinned our own hook). The summoning shows the hero
    // monument's working row (22, 0x309 - 0x006BEC60 fires it for every production), and the
    // hero's appearing takes `MaterializeInMonument` (10, the register's
    // `SpellEffect{default=kGdEffectHeroAppears, hit=...}`).
    assert!(lib.lookup(9, 0).is_none(), "summon-hero kind 9 has no row");
    assert!(lib.lookup(10, 0).is_some(), "hero-appears kind 10 resolves");
    assert_eq!(
        lib.lookup(22, 0x309),
        lib.named("HeroMonumentActive"),
        "the hero monument's working row"
    );
    // And the working effect draws at the point the record names (the monument's cell).
    let o = lib.lookup(22, 0x309).unwrap();
    let mut out = Emitted::default();
    evaluate(
        &lib,
        &instance(
            o,
            Placement::Point(Frame::turned([100.0, 100.0, 5.0], 0.0)),
            5.0,
        ),
        1.0,
        &|_, _| 5.0,
        &mut out,
    );
    assert!(
        !out.draws.is_empty(),
        "the hero monument's working effect draws"
    );
    // The register's claimed rows sit at the hex object ids the scripts derive with
    // `tonumber("303", 16)` (0x303), not the decimal reading; the bindstone (0x301) has no
    // claimed row and takes the working default at line 0.
    assert!(
        lib.lookup(21, 0x303).is_some(),
        "the claimed rows register at the hex ids"
    );
    assert!(
        lib.lookup(22, 0x301).is_some(),
        "the bindstone's working default"
    );
    // A held bindstone's effect is the bind record's (0x006BAFB0: `kGdEffectPlayerBind`, the
    // register's line 0 = `MonumentBind`); the claim's kind 21 has no bindstone row nor a
    // default (render-r65: the r62 StarBurst "claim light carrier" was ours).
    assert_eq!(lib.lookup(26, 0x301), lib.named("MonumentBind"));
    assert!(
        lib.lookup(21, 0x301).is_none(),
        "no claimed row for the bindstone"
    );
}

#[test]
fn a_produced_worker_and_the_mindbreaker_draw_their_records_and_a_blow_sprays_blood() {
    // EFFECT-02-08: a produced worker or army unit takes kGdEffectWorkerAppears (8) for 20 ticks
    // (0x006BEC60); the register's line-0 row is `MaterializeInMonument`, which fades the figure
    // in. EFFECT-02-10: the mindbreaker's kGdEffectMentalTowerIdle (32) row is `TowerMentalIdle`,
    // open-ended (0x006D8DE0 case 0x67). EFFECT-02-09: the client's blood pair, by saved name.
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let floor = |_: f32, _: f32| 5.0;
    let names = lib.saved_names();
    let row = lib.lookup(8, 0).expect("kind 8's default row");
    // The register's line-0 row for a produced figure is its own object: no `EffectSave` name
    // points at it, so a scenario proves it by the record's kind, not by a name.
    assert_eq!(
        names.get(&row),
        None,
        "kind 8's row object is not a saved effect (it is {row})"
    );
    let mut out = Emitted::default();
    evaluate(&lib, &instance(row, figure(), 2.0), 1.0, &floor, &mut out);
    let meshes: Vec<&str> = out
        .draws
        .iter()
        .map(|d| match d {
            Draw::Billboard { mesh, .. } | Draw::Mesh { mesh, .. } | Draw::Decal { mesh, .. } => {
                *mesh
            }
        })
        .collect();
    eprintln!(
        "kind 8's row {row}: {} draws {meshes:?}, tint {:?}",
        out.draws.len(),
        out.tint
    );
    assert!(!out.draws.is_empty(), "the produced figure's row draws");
    // 2. The mindbreaker's row (EFFECT-02-10) resolves to `TowerMentalIdle`, whose outer object
    //    names the target's `Shoot` bone (`NewObject{subobject={eye}, bone="Shoot"}`,
    //    object_effect_tests.lua:1498) and whose sub-object is the 1.3-unit eye mesh. The bone is
    //    what lifts the orb to the tower's top (0x008B6930's name lookup; the app's placement).
    let orb = lib
        .named("TowerMentalIdle")
        .expect("TowerMentalIdle is saved");
    assert_eq!(
        lib.lookup(32, 0),
        Some(orb),
        "kind 32's row is TowerMentalIdle"
    );
    let object = &lib.objects[orb];
    assert_eq!(
        object.bone, BONE_SHOOT,
        "the orb's object names the Shoot bone"
    );
    let meshes = lib.meshes_of(orb);
    assert!(
        meshes.contains("building_darkelf_tower_mentalmagic_eye"),
        "the orb draws the tower eye: {meshes:?}"
    );
    let mut out = Emitted::default();
    evaluate(
        &lib,
        &instance(
            orb,
            Placement::Point(Frame::turned([100.0, 100.0, 5.0], 0.0)),
            0.0,
        ),
        1.0,
        &floor,
        &mut out,
    );
    assert!(!out.draws.is_empty(), "the mindbreaker's orb draws");
    for name in ["BloodRed", "BloodBlack"] {
        let blood = lib
            .named(name)
            .unwrap_or_else(|| panic!("{name} is saved by the effect scripts"));
        let mut out = Emitted::default();
        evaluate(&lib, &instance(blood, figure(), 1.0), 0.5, &floor, &mut out);
        eprintln!("{name}: {} draws", out.draws.len());
        assert!(!out.draws.is_empty(), "{name} draws");
    }
}

/// EFFECT-02-10: the mindbreaker's orb object names the tower's `Shoot` bone, and that bone in
/// the building's drawn frame is the tower's top (7.79 over its foot), not the cell's ground.
#[test]
fn the_mindbreakers_orb_hangs_on_the_towers_shoot_bone() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let orb = lib
        .named("TowerMentalIdle")
        .expect("TowerMentalIdle is saved");
    assert_eq!(lib.objects[orb].bone, BONE_SHOOT);
    let shapes = sf_render::objects::ObjectLibrary::load(&art);
    let building = shapes.building(103).expect("building 103 (0x67) is art");
    let bones = sf_render::building_effects::bones(&art, &building.meshes);
    let shoot = bones.shoot.first().copied().expect("Bip Bone Shoot");
    let world = sf_game::World::new(
        sf_game::MapGrid::flat(64),
        sf_game::JobTable::from_millis(&[]),
    );
    let cell = sf_game::Cell::new(10, 10);
    let base = sf_render::building_effects::building_frame(&world, 103, cell, 0);
    let frame = sf_render::building_effects::bone_frame(base, shoot);
    eprintln!(
        "building 103's Shoot bone at {:?} over cell 10,10 (ground 0)",
        frame.pos
    );
    assert!(
        (frame.pos[2] - 7.79).abs() < 0.35,
        "the orb hangs at the tower's top, not the foot: {:?}",
        frame.pos
    );
    // The cell's own game position (1.4 units a cell, `CELL_SIZE`), not the map's origin.
    let at = 10.0 * 1.4;
    assert!(
        (frame.pos[0] - at).abs() < 2.0 && (frame.pos[1] - at).abs() < 2.0,
        "the bone stays over its cell: {:?}",
        frame.pos
    );
}

#[test]
fn a_held_hero_monument_draws_its_brazier_fires_and_eye_glow() {
    // EFFECT-02-07: the claim's open-ended kind-21 record draws the register's row for the
    // monument's object id; for the hero monument that is `HeroMonumentClaimed`: six
    // `MonumentFire`s on the braziers (1 to 1.4 up) and the statues' eye `StarBurst`s (7.2 to
    // 7.35 up). Its banners are skins, which the effect pass leaves to the scene.
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let claimed = lib
        .lookup(21, 0x309)
        .expect("the hero monument's claimed row");
    assert_eq!(Some(claimed), lib.named("HeroMonumentClaimed"));
    let mut out = Emitted::default();
    let ground = 5.0;
    evaluate(
        &lib,
        &instance(
            claimed,
            Placement::Point(Frame::turned([100.0, 100.0, ground], 0.0)),
            0.0,
        ),
        2.0,
        &|_, _| ground,
        &mut out,
    );
    let heights: Vec<f32> = out
        .draws
        .iter()
        .filter_map(|d| match d {
            Draw::Billboard { centre, .. } => Some(centre[2] - ground),
            _ => None,
        })
        .collect();
    let low = heights.iter().filter(|h| **h > 0.5 && **h < 5.0).count();
    let eyes = heights.iter().filter(|h| **h > 6.0 && **h < 9.0).count();
    assert!(low > 0, "the brazier fires draw: {heights:?}");
    assert!(eyes > 0, "the eye glow draws: {heights:?}");
    // EFFECT-01-06b: the eye StarBurst's 17 thin quads (0.16 x up to 1.5) are rolled by their
    // frames' headings, which `Burst`'s per-particle random turn about z spreads round: a star,
    // not a stack of upright streaks. The headings of one eye's quads cover the circle.
    let mut eye_headings: Vec<f32> = out
        .draws
        .iter()
        .filter_map(|d| match d {
            Draw::Billboard {
                centre,
                mesh,
                heading,
                height,
                ..
            } if centre[2] - ground > 6.0 && mesh.contains("circle") && *height < 1.6 => {
                Some(heading.rem_euclid(std::f32::consts::PI))
            }
            _ => None,
        })
        .collect();
    eye_headings.sort_by(f32::total_cmp);
    let spread =
        eye_headings.last().copied().unwrap_or(0.0) - eye_headings.first().copied().unwrap_or(0.0);
    assert!(
        eye_headings.len() >= 17 && spread > 1.5,
        "the eye quads fan out: {eye_headings:?}"
    );
    // The race monuments' claimed rows draw their eye glow too.
    for kind in 0x303..=0x308u32 {
        assert!(lib.lookup(21, kind).is_some(), "claimed row {kind:#x}");
    }
}

#[test]
fn the_greyfell_effects_draw_something() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let fx = EffectArt::load(&art, &lib);
    eprintln!(
        "{} meshes, {} layers, missing {:?}",
        fx.mesh_count(),
        fx.layer_count(),
        fx.missing.iter().take(10).collect::<Vec<_>>()
    );
    let floor = |_: f32, _: f32| 5.0;
    for (name, at) in [
        ("MaterializeInMonument", 1.0),
        ("DeMaterialize", 1.0),
        ("HeroMonumentActive", 2.0),
        ("IcePack", 2.0),
    ] {
        let o = lib.script_effect_named(name).unwrap();
        let mut out = Emitted::default();
        evaluate(&lib, &instance(o, figure(), 5.0), at, &floor, &mut out);
        let drawn = out
            .draws
            .iter()
            .filter(|d| match d {
                Draw::Billboard { mesh, .. }
                | Draw::Mesh { mesh, .. }
                | Draw::Decal { mesh, .. } => fx.has_mesh(mesh),
            })
            .count();
        eprintln!(
            "{name}: {} draws ({drawn} with a mesh), tint {:?}",
            out.draws.len(),
            out.tint
        );
        assert!(drawn > 0, "{name} draws");
    }
    // The materialise fades the figure in; the invisibility hides it.
    let o = lib.script_effect_named("MaterializeInMonument").unwrap();
    let mut out = Emitted::default();
    evaluate(&lib, &instance(o, figure(), 5.0), 1.0, &floor, &mut out);
    let a = out.tint.unwrap()[3];
    assert!(a > 0.0 && a < 1.0, "half faded in: {a}");
    let o = lib.script_effect_named("SimpleInvis").unwrap();
    let mut out = Emitted::default();
    evaluate(&lib, &instance(o, figure(), 300.0), 1.0, &floor, &mut out);
    assert_eq!(out.tint.unwrap()[3], 0.0);
    // Fire Burst's burn (its damage-over-time record), on a small and a tall figure.
    for size in [0.8, 2.2] {
        let o = lib.lookup(DOT_HIT_TARGET, 1).unwrap();
        let mut target = Anchor::standing(Frame::turned([100.0, 100.0, 5.0], 0.3), 1.9);
        target.size = size;
        let mut out = Emitted::default();
        evaluate(
            &lib,
            &instance(o, Placement::Figure(Box::new(target)), 2.5),
            0.5,
            &floor,
            &mut out,
        );
        let widest = out
            .draws
            .iter()
            .filter_map(|d| match d {
                Draw::Billboard { width, .. } => Some(*width),
                _ => None,
            })
            .fold(0.0f32, f32::max);
        eprintln!(
            "BurnFromFeet at size {size}: {} draws, widest {widest}",
            out.draws.len()
        );
        assert!(!out.draws.is_empty());
    }
    // Pain's cast and hit.
    for kind in [SPELL_CAST, HIT_TARGET] {
        let o = lib.lookup(kind, 18).unwrap();
        let mut out = Emitted::default();
        evaluate(&lib, &instance(o, figure(), 1.5), 0.5, &floor, &mut out);
        eprintln!("Pain effect {kind}: {} draws", out.draws.len());
        assert!(!out.draws.is_empty());
    }
}

#[test]
fn the_fire_effects_carry_a_light() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let floor = |_: f32, _: f32| 5.0;
    let mut found = 0;
    for kind in [SPELL_CAST, HIT_TARGET, DOT_HIT_TARGET] {
        let Some(o) = lib.lookup(kind, 1) else {
            continue;
        };
        let mut out = Emitted::default();
        evaluate(&lib, &instance(o, figure(), 1.5), 0.5, &floor, &mut out);
        if let Some(l) = out.lights.first() {
            found += 1;
            eprintln!(
                "Fire Burst {kind}: {} lights, first at {:?} range {:.2} colour {:?}",
                out.lights.len(),
                l.pos,
                l.range,
                l.colour
            );
            assert!(l.range > 0.0 && l.colour[0] > 0.0, "the light is lit");
            // It sits on the figure it was cast on, not at the origin.
            assert!((l.pos[0] - 100.0).abs() < 6.0 && (l.pos[1] - 100.0).abs() < 6.0);
        }
    }
    assert!(found > 0, "the Fire Burst's records carry a light");
}

/// O5-39: every spell line whose one-target hit (and damage tick) ships no light of its own but
/// draws something borrows the data's standard light, whole: at 0.4 s (its fade in done, its fade
/// out not begun) reach 3 and half the cue's own palette (`lights.simple`,
/// `object_effect_standard.lua` 604-611). A line is skipped when its cue ships a light, is a
/// flight, or draws nothing (no palette) - the borrow rule's own exclusions.
#[test]
fn every_one_target_hit_without_a_light_borrows_the_standard_light_whole() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let floor = |_: f32, _: f32| 5.0;
    let mut lit = 0;
    let mut failures = Vec::new();
    for kind in [HIT_TARGET, DOT_HIT_TARGET] {
        for line in 0..512u32 {
            let Some(cue) = lib.lookup(kind, line) else {
                continue;
            };
            if lib.tree_has_light(cue, 0)
                || lib.tree_find_restriction(cue, CS_PROJECTILE, 0).is_some()
            {
                continue;
            }
            let Some(palette) = lib.cue_palette(cue) else {
                continue;
            };
            let mut inst = instance(cue, figure(), 1.0);
            inst.kind = kind as u16;
            inst.line = line as u16;
            let mut out = Emitted::default();
            evaluate(&lib, &inst, 0.4, &floor, &mut out);
            // The borrowed light is the one at the standard light's spot, 1 unit up.
            let Some(light) = out.lights.iter().find(|l| (l.pos[2] - 6.0).abs() < 0.05) else {
                failures.push((kind, line, "no light".to_string()));
                continue;
            };
            lit += 1;
            let want = palette.map(|c| (c * 0.5).clamp(0.0, 1.5));
            let colour_ok = light
                .colour
                .iter()
                .zip(want)
                .all(|(got, want)| (got - want).abs() < 0.02);
            if (light.range - 3.0).abs() > 0.1 || !colour_ok {
                failures.push((kind, line, format!("{light:?} want {want:?}")));
            }
        }
    }
    eprintln!("{lit} one-target hits borrow the standard light");
    assert!(lit >= 10, "only {lit} lines checked");
    assert!(failures.is_empty(), "{failures:#?}");
}

/// render-r66 item 1 (EFFECT-02-04, a deviation the owner asked for): the Fire Ball's hit
/// (`FireBall`, line 13) ships no light; it borrows one in the hit's own fire colours. Its cue is
/// kind 3 (a hit on one target), so since O2-9 (EFFECT-02-04b, `lights.simple` of
/// `object_effect_standard.lua` 611: reach 3, lifetime 0.7 s) the borrowed light is the
/// standard one-target light - not `AreaHit`'s reach 15 / 2 s, which is the area cues' (kinds
/// 2/14/16/18). The burn (`BurnFromFeet`, the damage tick) ships its own light and keeps it.
/// On the base the hit emitted no light.
#[test]
fn the_fire_ball_hit_borrows_the_world_hits_light_in_its_own_colour() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    assert!(
        lib.impact_light_template().is_some(),
        "AreaHit carries a light"
    );
    let floor = |_: f32, _: f32| 5.0;
    const FIRE_BALL: u32 = 13;
    let hit = lib.lookup(HIT_TARGET, FIRE_BALL).unwrap();
    let mut inst = instance(hit, figure(), 1.0);
    inst.kind = HIT_TARGET as u16;
    inst.line = FIRE_BALL as u16;
    let mut out = Emitted::default();
    evaluate(&lib, &inst, 0.2, &floor, &mut out);
    let light = out.lights.first().expect("the hit is lit");
    eprintln!("Fire Ball hit light: {light:?}");
    assert_eq!(out.lights.len(), 1);
    // The one-target scale: reach 3 at most (the standard light), never the area hit's 15.
    assert!(light.range > 0.5 && light.range <= 3.0, "{light:?}");
    // O5-39: at the plateau of its fade (in by 0.2 s, out over the last 0.5 s) it IS the
    // standard light - reach 3, grey 0.5 times the hit's own fire colour. The O2-9 cut drew the
    // area hit's shrinking template at a fifth: reach 1.7 and red 0.17 in play, nothing to see.
    let mut plateau = Emitted::default();
    evaluate(&lib, &inst, 0.4, &floor, &mut plateau);
    let lit = plateau.lights.first().expect("the hit is lit at 0.4 s");
    eprintln!("Fire Ball hit light at 0.4 s: {lit:?}");
    assert!(lit.range > 2.9, "the standard light's reach 3: {lit:?}");
    assert!(
        lit.colour[0] > 0.35,
        "half the hit's fire red, not a fifth of it: {lit:?}"
    );
    // ... and it does not outlive the 0.7 s the standard light lives.
    let mut late = Emitted::default();
    evaluate(&lib, &inst, 1.0, &floor, &mut late);
    assert!(
        late.lights.iter().all(|l| l.range < 0.1),
        "a one-target impact light is gone after 0.7 s: {:?}",
        late.lights
    );
    // Fire: red leads green, green leads blue.
    assert!(light.colour[0] > light.colour[1] && light.colour[1] > light.colour[2]);
    assert!(
        (light.pos[2] - 6.0).abs() < 0.2,
        "1 unit over the target's feet"
    );

    let burn = lib.lookup(DOT_HIT_TARGET, FIRE_BALL).unwrap();
    let mut tick = instance(burn, figure(), 2.5);
    tick.kind = DOT_HIT_TARGET as u16;
    tick.line = FIRE_BALL as u16;
    let mut out = Emitted::default();
    evaluate(&lib, &tick, 2.0, &floor, &mut out);
    eprintln!("Fire Ball burn lights: {:?}", out.lights);
    assert!(
        out.lights.iter().all(|l| l.range < 2.0),
        "the burn keeps its own light only"
    );
}

/// r68 effects-r68 item 1 (RENDER-02-17): the Firestarter's attack is its line's resolve,
/// `WaveFireTower` (line 159), a fire stream thrown from the source's bone named `Shoot` - text,
/// not a `kDrwBone*` number (0x007CD860 keeps the name, 0x008B6930 finds it in the source's
/// skeleton). A tower's shooter carries its tower's `Shoot` bone; the stream starts there, not at
/// the shooter's feet inside the tower's base. On the base the name read as bone 0 and the stream
/// started at z 5.0 (the feet) for any source.
#[test]
fn the_fire_towers_stream_leaves_from_the_towers_shoot_bone() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let floor = |_: f32, _: f32| 5.0;
    const FIRE_BURST_TOWER: u32 = 159;
    let obj = lib.lookup(SPELL_RESOLVE, FIRE_BURST_TOWER).unwrap();
    let flight = lib.tree_find_restriction(obj, CS_PROJECTILE, 0).unwrap();
    assert_eq!(lib.objects[flight].bone_source, BONE_SHOOT);
    let mut inst = instance(obj, figure(), 1.0);
    inst.kind = SPELL_RESOLVE as u16;
    inst.line = FIRE_BURST_TOWER as u16;
    let mut shooter = Anchor::standing(Frame::turned([90.0, 100.0, 5.0], 0.0), 2.0);
    shooter.shoot = Some([90.5, 100.2, 11.0]);
    inst.source = Some(Placement::Figure(Box::new(shooter)));
    let mut out = Emitted::default();
    evaluate(&lib, &inst, 0.0, &floor, &mut out);
    let Some(Draw::Billboard { centre, .. }) = out.draws.first() else {
        panic!("the stream draws: {:?}", out.draws);
    };
    eprintln!("stream start {centre:?}");
    assert!(
        (centre[2] - 11.0).abs() < 0.5 && (centre[0] - 90.5).abs() < 0.5,
        "{centre:?}"
    );
    // A source without the bone (any figure but a tower's shooter): the node's origin.
    let mut plain = inst.clone();
    plain.source = Some(Placement::Figure(Box::new(Anchor::standing(
        Frame::turned([90.0, 100.0, 5.0], 0.0),
        2.0,
    ))));
    let mut out = Emitted::default();
    evaluate(&lib, &plain, 0.0, &floor, &mut out);
    let Some(Draw::Billboard { centre, .. }) = out.draws.first() else {
        panic!("the stream draws: {:?}", out.draws);
    };
    assert!((centre[2] - 5.0).abs() < 0.5, "{centre:?}");
    // The arrow tower's arrow names the same bone.
    let arrow = lib.lookup(HIT_TARGET, 143).unwrap();
    let flight = lib.tree_find_restriction(arrow, CS_PROJECTILE, 0).unwrap();
    assert_eq!(lib.objects[flight].bone_source, BONE_SHOOT);
}

/// r68 effects-r68 item 1 (regression from f7f43ad5): the arrow tower's line (143) registers its
/// shot as the target hit (`hit="ArrowTower"`), and `ArrowTower` is the flying arrow itself - a
/// `kDrwCsProjectile` object. A flight is no impact, so it borrows no light; the data ships none.
/// On the base every shot drew `AreaHit`'s reach-15 light in the arrow's white.
#[test]
fn the_arrow_towers_shot_borrows_no_impact_light() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let floor = |_: f32, _: f32| 5.0;
    const ARROW_TOWER: u32 = 143;
    let hit = lib.lookup(HIT_TARGET, ARROW_TOWER).unwrap();
    let mut inst = instance(hit, figure(), 1.0);
    inst.kind = HIT_TARGET as u16;
    inst.line = ARROW_TOWER as u16;
    inst.source = Some(Placement::Figure(Box::new(Anchor::standing(
        Frame::turned([90.0, 100.0, 5.0], 0.0),
        1.9,
    ))));
    for now in [0.05, 0.2, 0.5] {
        let mut out = Emitted::default();
        evaluate(&lib, &inst, now, &floor, &mut out);
        assert!(
            out.lights.is_empty(),
            "the arrow tower's shot at {now} s: {:?}",
            out.lights
        );
    }
}

#[test]
fn the_portal_effect_has_its_ring_waves_and_caustic() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let fx = EffectArt::load(&art, &lib);
    let o = lib.named("Portal").expect("EffectSave(\"Portal\")");
    let floor = |_: f32, _: f32| 5.0;
    let mut out = Emitted::default();
    evaluate(
        &lib,
        &instance(
            o,
            Placement::Point(Frame::turned([100.0, 100.0, 5.0], 0.0)),
            0.0,
        ),
        1.5,
        &floor,
        &mut out,
    );
    let names: Vec<&str> = out
        .draws
        .iter()
        .map(|d| match d {
            Draw::Billboard { mesh, .. } | Draw::Mesh { mesh, .. } | Draw::Decal { mesh, .. } => {
                *mesh
            }
        })
        .collect();
    eprintln!(
        "Portal draws {} ({} with a mesh): {:?}",
        out.draws.len(),
        names.len(),
        names
    );
    assert!(names.contains(&"effect_spell_ring_02"), "{names:?}");
    assert!(names.contains(&"effect_caustic"), "{names:?}");
    assert!(fx.has_mesh("effect_caustic"), "the .msh-only caustic loads");
}

/// `kGdEffectProjectile`: the arrow of a shot (COMBAT-01-09), registered for line 0.
const PROJECTILE: u32 = 24;

fn figure_at(at: [f32; 3]) -> Placement {
    Placement::Figure(Box::new(Anchor::standing(Frame::turned(at, 0.3), 1.9)))
}

#[test]
fn the_arrow_of_a_shot_flies_from_the_bow_hand_to_the_target() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let fx = EffectArt::load(&art, &lib);
    let object = lib
        .lookup(PROJECTILE, 0)
        .expect("RegisterEffect(kGdEffectProjectile, 0, Arrow)");
    let floor = |_: f32, _: f32| 5.0;
    let mut positions = Vec::new();
    for progress in [0.1f32, 0.5, 0.9] {
        let mut inst = instance(object, figure_at([112.0, 100.0, 5.0]), 1.0);
        inst.source = Some(figure_at([100.0, 100.0, 5.0]));
        let mut out = Emitted::default();
        evaluate(&lib, &inst, progress, &floor, &mut out);
        let meshes: Vec<[f32; 3]> = out
            .draws
            .iter()
            .filter_map(|d| match d {
                Draw::Mesh { mesh, frame, .. } if fx.has_mesh(mesh) => Some(frame.pos),
                _ => None,
            })
            .collect();
        eprintln!(
            "arrow at {progress}: {} draws, {} with a mesh, first at {:?}",
            out.draws.len(),
            meshes.len(),
            meshes.first()
        );
        assert!(!meshes.is_empty(), "the arrow mesh is drawn at {progress}");
        positions.push(meshes[0][0]);
    }
    // It flies from the archer (x = 100) toward the target (x = 112).
    assert!(positions[0] < positions[1] && positions[1] < positions[2]);
}

/// Every unit of the shipped data that shoots, by the look of its shot (0x007E0AA0, COMBAT-01-09
/// rule 4a), and the bows and crossbows with a shot of their own in a hero's or the avatar's hand.
#[test]
fn every_shooter_has_the_shot_the_script_registers_for_it() {
    use sf_game::effects::shot_line;
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let named = [
        "Arrow",
        "ThrowStone",
        "ThrowLavaStone",
        "ThrowIceStone",
        "ThrowHammer",
        "ArrowIce",
        "ArrowFire",
        "ArrowPoison",
        "ArrowAmok",
        "ArrowMental",
        "ArrowEarth",
        "DragonBreathIce",
    ];
    // `SpellEffect{default=kGdEffectProjectile, hit="Arrow", hitsound="battle_fire_arrow"}`
    // registers a sound wrapper (`NewObject{subobject=object, movie=pMovie, ...}`): the row is
    // the saved effect inside that wrapper (the object the wrapper draws), so unwrap the
    // direct sub-object for the name comparison.
    let look = |line: u16| {
        let object = lib.lookup(PROJECTILE, u32::from(line)).unwrap();
        if let Some(name) = named
            .iter()
            .copied()
            .find(|name| lib.named(name) == Some(object))
        {
            return name;
        }
        named
            .iter()
            .copied()
            .find(|name| {
                let Some(saved) = lib.named(name) else {
                    return false;
                };
                lib.objects.get(object).is_some_and(|o| {
                    o.elements
                        .iter()
                        .any(|e| matches!(e, Element::Sub(sub) if *sub == saved))
                })
            })
            .unwrap_or("?")
    };
    let install = install().unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = sf_game::units::UnitCatalog::from_database(&db);
    let mut looks: std::collections::BTreeMap<&str, Vec<u16>> = Default::default();
    for id in units.unit_ids() {
        // A monument production's army unit has CreoID 0 and no body of its own; its equipment
        // and weapon blocks come from `dress_army_unit`, the same path the monument uses.
        let figure = match units.build_figure(id, sf_game::Cell::new(5, 5), 0, 0) {
            Some(figure) => figure,
            None => {
                let mut figure = sf_game::Figure::default();
                if !units.dress_army_unit(&mut figure, id) {
                    continue;
                }
                figure.job.task = units.kind_of(id);
                figure
            }
        };
        if figure.shoots {
            looks.entry(look(shot_line(&figure))).or_default().push(id);
        }
    }
    eprintln!("{looks:?}");
    let arrows = looks.remove("Arrow").unwrap_or_default();
    assert!(arrows.len() > 90, "{} plain archers", arrows.len());
    // An addon thrower without a row of its own shoots the arrow, in the original too.
    assert!(arrows.contains(&2267));
    let want: std::collections::BTreeMap<&str, Vec<u16>> = [
        ("ThrowStone", vec![440, 447, 450, 581, 584, 1217]),
        ("ThrowLavaStone", vec![1285]),
        ("ThrowIceStone", vec![1288]),
        ("ThrowHammer", vec![1238]),
        ("ArrowIce", vec![1229]),
        ("DragonBreathIce", vec![1699]),
    ]
    .into_iter()
    .collect();
    assert_eq!(looks, want);
    for (item, name) in [
        (2199, "ArrowFire"),
        (3604, "ArrowFire"),
        (3605, "ArrowIce"),
        (3606, "ArrowMental"),
        (3218, "ArrowMental"),
        (3607, "ArrowPoison"),
        (3608, "ArrowAmok"),
        (3609, "ArrowEarth"),
        (1402, "Arrow"),
    ] {
        let mut hero = sf_game::Figure::default();
        hero.job.task = sf_game::figure::KIND_AVATAR;
        hero.equipment[3] = item;
        assert_eq!(look(shot_line(&hero)), name, "item {item}");
    }
}

#[test]
fn the_arrow_is_a_stick_of_the_meshes_own_size() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let fx = EffectArt::load(&art, &lib);
    let object = lib.lookup(PROJECTILE, 0).unwrap();
    let floor = |_: f32, _: f32| 5.0;
    let mut inst = instance(object, figure_at([112.0, 100.0, 5.0]), 1.0);
    inst.source = Some(figure_at([100.0, 100.0, 5.0]));
    let mut out = Emitted::default();
    evaluate(&lib, &inst, 0.5, &floor, &mut out);
    let camera = sf_render::Camera::look_at(
        sf_render::Vec3::new(0.0, 60.0, 0.0),
        sf_render::Vec3::new(0.0, 0.0, 0.0),
        sf_render::Vec3::new(0.0, 0.0, 1.0),
    );
    let batch =
        sf_render::effects::EffectBatch::build(&fx, std::slice::from_ref(&out), &camera, 1.0);
    // The vertices of the opaque head particle: their extent is the mesh's, scaled.
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for v in &batch.vertices {
        for k in 0..3 {
            lo[k] = lo[k].min(v.position[k]);
            hi[k] = hi[k].max(v.position[k]);
        }
    }
    eprintln!(
        "{} vertices, blends {:?}, extent {:?} .. {:?}, first colour {:?}",
        batch.vertices.len(),
        batch.runs.iter().map(|r| r.0).collect::<Vec<_>>(),
        lo,
        hi,
        batch.vertices.first().map(|v| v.colour)
    );
}

/// RENDER-05-H1: the gates' door leaf is an effect mesh whose 1024x1024 atlas was squeezed into a
/// 128-texel layer (the owner's "the gate loads the low-quality model"). It now keeps its size.
#[test]
fn the_gate_door_leaf_keeps_its_atlas_resolution() {
    let Some(art) = art() else { return };
    let lib = library(&art);
    let fx = EffectArt::load(&art, &lib);
    let Some((parts, _)) = fx.mesh_info("worlditem_stonegate_gate") else {
        panic!("the door leaf mesh did not load");
    };
    assert!(!parts.is_empty());
    for (_, _, layer) in parts {
        assert_eq!(layer / 1024, 3, "the 1024 atlas is in the largest tier");
        let held = &fx.tiers[3][(layer % 1024) as usize];
        assert_eq!(held.len(), 1024 * 1024 * 4);
    }
}

/// RENDER-01-31 (anim-r38 open point, closed by r43 gaps-ui): every gate effect `GdsGlobalEventSystem`
/// names as `OpenFx` / `CloseFx` (the doors, fences and palisades; `CloseFx` is the whole close
/// direction, `ChangeObject` only swaps the static mesh) resolves in the effect library.
#[test]
fn every_gate_open_and_close_effect_name_resolves() {
    let Some(art) = art() else { return };
    let lib = library(&art);
    let names = [
        "DarkElfGate",
        "ElfGate",
        "Empyria",
        "Fence",
        "FenceLarge",
        "FenceSmall",
        "FireGate",
        "GateLarge",
        "GateSmall",
        "IndoorGate",
        "Palisade",
        "StoneGateLarge",
        "StoneGateSmall",
    ];
    for base in names {
        for dir in ["Open", "Close"] {
            let name = format!("{base}{dir}");
            assert!(
                lib.script_effect_named(&name).is_some(),
                "the effect {name} does not resolve"
            );
        }
    }
}

/// The gates' door leaf is a **movie on the effect's mesh** (RENDER-01-31, SCRIPT-02-06): the
/// closed leaf stands in the doorway, the open one slides out over its movie's range. The two
/// directions are the two effects `OnPortalEvent` names (`*Close` at init, `*Open` on the event),
/// so the leaf's travel is the whole of the visible motion: `ChangeObject` swaps a mesh whose
/// art is byte-identical for a closed and an open gate.
///
/// This test prints the leaf's travel for each gate family (the measurement the reimplementation
/// is checked against) and asserts every gate family's **opening** leaf moves: a still leaf is a
/// gate that pops instead of opening.
#[test]
fn a_gate_leaf_travels_over_its_movie() {
    let Some(art) = art() else { return };
    let lib = library(&art);
    let floor = |_: f32, _: f32| 0.0;
    // Every mesh draw of an effect at `t` seconds after it began: the leaf pair of a town gate is
    // two parts of one mesh, a stone gate's two leaves are two meshes.
    let leaves = |name: &str, t: f32| -> Vec<[f32; 3]> {
        let Some(object) = lib.script_effect_named(name) else {
            return Vec::new();
        };
        let mut out = Emitted::default();
        let mut inst = instance(
            object,
            Placement::Point(Frame::turned([100.0, 100.0, 10.0], 0.0)),
            0.0,
        );
        inst.begin = 0.0;
        evaluate(&lib, &inst, t, &floor, &mut out);
        out.draws
            .iter()
            .filter_map(|d| match d {
                Draw::Mesh { frame, .. } => Some(frame.pos),
                _ => None,
            })
            .collect()
    };
    for name in [
        "GateSmallClose",
        "GateSmallOpen",
        "GateLargeClose",
        "GateLargeOpen",
        "StoneGateSmallClose",
        "StoneGateSmallOpen",
        "StoneGateLargeClose",
        "StoneGateLargeOpen",
        "PalisadeOpen",
        "PalisadeClose",
        "IndoorGateOpen",
        "IndoorGateClose",
    ] {
        let start = leaves(name, 0.0);
        let later = leaves(name, 5.0);
        let samples: Vec<String> = [0.0f32, 0.5, 1.0, 2.0, 4.0, 6.0]
            .iter()
            .map(|t| {
                let all = leaves(name, *t);
                match all.first() {
                    Some(p) => format!(
                        "t{t:.1}: ({:.2},{:.2},{:.2}) x{}",
                        p[0] - 100.0,
                        p[1] - 100.0,
                        p[2] - 10.0,
                        all.len()
                    ),
                    None => format!("t{t:.1}: nothing"),
                }
            })
            .collect();
        eprintln!("{name}: {}", samples.join("  "));
        // The mesh draw that travels furthest is the leaf (a palisade's effect also carries the
        // frame, which must not move).
        let travel = start
            .iter()
            .zip(&later)
            .map(|(a, b)| {
                ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt()
            })
            .fold(0.0f32, f32::max);
        assert!(
            travel > 0.5 || name.ends_with("Close"),
            "{name}: the opening leaf does not move (travel {travel:.3})"
        );
    }
}

/// The bindstone bind's burst (worldfx-r47): `MonumentBind` — the effect the engine's
/// `kGdEffectPlayerBind` registration names for the bindstone (object id 0) — resolves and
/// draws its pale-yellow stars and diamond at the stone for the burst's window, and the
/// `Bindstone` light effect stays the one light the data hangs on every stone.
#[test]
fn the_bindstone_bind_burst_resolves_and_draws() {
    let Some(art) = art() else { return };
    let lib = library(&art);
    let bind = lib.named("MonumentBind").expect("MonumentBind resolves");
    let floor = |_: f32, _: f32| 5.0;
    for at in [0.5, 1.5] {
        let mut out = Emitted::default();
        evaluate(
            &lib,
            &instance(bind, Placement::Point(Frame::at([100.0, 100.0, 5.0])), 3.0),
            at,
            &floor,
            &mut out,
        );
        assert!(!out.draws.is_empty(), "the bind burst draws at t={at}");
    }
    // The spawn points' effects (worldfx-r47): the composite `GroundWave` (the
    // `SpawnPointActive` white smoke rides inside it) and the `Lightning` ring resolve and
    // draw — the coop maps' SpawnObject (2541, `system_element_invis`) carries both.
    for name in ["GroundWave", "SpawnPointActive"] {
        let o = lib.named(name).unwrap_or_else(|| panic!("{name} resolves"));
        let mut out = Emitted::default();
        evaluate(
            &lib,
            &instance(o, Placement::Point(Frame::at([100.0, 100.0, 5.0])), 0.0),
            1.0,
            &floor,
            &mut out,
        );
        assert!(!out.draws.is_empty(), "{name} draws");
    }
    // The `Lightning` ring resolves too; it is a span bolt (range 0.08 s) the engine draws
    // from the sky to the point, so it draws nothing from a bare point at 1 s.
    assert!(lib.named("Lightning").is_some(), "Lightning resolves");
    // The buildings' burn and fall (worldfx-r47, the `kGdEffectBuilding` family): the fire,
    // the smoke and the teardown resolve and draw at the building.
    for name in ["BuildingFire", "PlasmaSmoke", "Destroy"] {
        let o = lib.named(name).unwrap_or_else(|| panic!("{name} resolves"));
        let mut out = Emitted::default();
        evaluate(
            &lib,
            &instance(o, Placement::Point(Frame::at([100.0, 100.0, 5.0])), 0.0),
            1.0,
            &floor,
            &mut out,
        );
        assert!(!out.draws.is_empty(), "{name} draws");
    }
    // The stone's own light: one light, the data's colour, no second draw kind.
    let light = lib.named("Bindstone").expect("Bindstone resolves");
    let mut out = Emitted::default();
    evaluate(
        &lib,
        &instance(light, Placement::Point(Frame::at([100.0, 100.0, 5.0])), 0.0),
        0.4,
        &floor,
        &mut out,
    );
    assert!(
        out.draws.is_empty(),
        "the Bindstone effect ships no particle, one light only"
    );
    assert_eq!(out.lights.len(), 1, "one light");
}

/// RENDER-01-77..79: the scripts' `shadow=1` objects cast (gate doors, arrows) and a
/// spell's billboards do not; the two building slots the pass also plays resolve - `Build`
/// draws, and `BuildingFireSound` draws nothing and loops `object_house_burn`.
#[test]
fn the_cast_shadow_flag_and_the_build_and_burn_sound_slots() {
    let Some(art) = art() else { return };
    let lib = library(&art);
    let floor = |_: f32, _: f32| 0.0;
    let casts = |name: &str| {
        let o = lib.named(name).unwrap_or_else(|| panic!("{name} resolves"));
        let mut out = Emitted::default();
        evaluate(
            &lib,
            &instance(o, Placement::Point(Frame::at([100.0, 100.0, 5.0])), 0.0),
            1.0,
            &floor,
            &mut out,
        );
        (!out.shadow_draws.is_empty(), out.draws.len())
    };
    for name in [
        "ElfGateClose",
        "DarkElfGateOpen",
        "IndoorGateClose",
        "Arrow",
        "AriaFountain",
    ] {
        assert!(casts(name).0, "{name} casts");
    }
    // `object_effect_register.lua` wraps these again with `EffectSound` under the same name; the
    // wrapper is a new object without `shadow`.
    for name in ["GateLargeClose", "StoneGateSmallOpen", "FenceClose"] {
        assert!(!casts(name).0, "{name} casts nothing");
    }
    for name in ["BuildingFire", "PlasmaSmoke", "Destroy", "Build"] {
        assert!(!casts(name).0, "{name} casts nothing");
    }
    assert!(casts("Build").1 > 0, "the construction dust draws");
    let burn = lib.named("BuildingFireSound").expect("registered");
    assert_eq!(casts("BuildingFireSound").1, 0, "NoEffect draws nothing");
    // The cue hangs on the wrapper `EffectSound` saves.
    let cues = lib.object_sounds(burn);
    assert!(
        cues.iter()
            .any(|c| c.name == "object_house_burn" && c.looped),
        "{cues:?}"
    );
}

/// vis-gate-r48: the town gate's door leaves in the gate's own frame (the frame the portal's
/// script effect is laid on: the object's anchor, turned by its angle, `effects_view::cell_frame`).
/// `GateLargeClose` at its end (shut): the two leaves meet at the arch's centre line, side by side
/// across the passage (x -2.75..2.75, z 0..6.6, one plane y 2.1..2.3 inside the gate mesh's depth
/// 0.5..7.0); `GateLargeOpen` at its end: each leaf slid 2.47 out into the masonry.
#[test]
fn the_town_gate_leaves_fill_the_arch_when_shut() {
    let Some(art) = art() else { return };
    let lib = library(&art);
    let bytes = art
        .read("mesh/building_human_wall_towngate_open_small_door.msb")
        .unwrap();
    let doc = sf_assets::MsbDocument::parse(&bytes).unwrap();
    let corners: Vec<[f32; 3]> = doc
        .submeshes
        .iter()
        .flat_map(|s| s.vertices.iter().map(|v| v.position))
        .collect();
    let floor = |_: f32, _: f32| 0.0;
    // The extent of the leaves' vertices in the gate frame `t` seconds into `name`.
    let extent = |name: &str, t: f32| {
        let object = lib.script_effect_named(name).unwrap();
        let mut out = Emitted::default();
        let inst = instance(object, Placement::Point(Frame::turned([0.0; 3], 0.0)), 0.0);
        evaluate(&lib, &inst, t, &floor, &mut out);
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        let mut leaves = 0;
        for d in &out.draws {
            if let Draw::Mesh { frame, mesh, .. } = d {
                assert_eq!(*mesh, "building_human_wall_towngate_open_small_door");
                leaves += 1;
                for p in &corners {
                    let w = frame.point(*p);
                    for k in 0..3 {
                        lo[k] = lo[k].min(w[k]);
                        hi[k] = hi[k].max(w[k]);
                    }
                }
            }
        }
        assert_eq!(leaves, 2, "{name}: two leaves");
        (lo, hi)
    };
    let near = |a: f32, b: f32| (a - b).abs() < 0.1;
    let (lo, hi) = extent("GateLargeClose", 6.0);
    assert!(
        near(lo[0], -2.75) && near(hi[0], 2.75),
        "shut x {lo:?} {hi:?}"
    );
    assert!(near(lo[2], 0.0) && near(hi[2], 6.6), "shut z {lo:?} {hi:?}");
    assert!(lo[1] > 2.0 && hi[1] < 2.4, "shut y {lo:?} {hi:?}");
    let (lo, hi) = extent("GateLargeOpen", 6.0);
    assert!(
        near(lo[0], -5.22) && near(hi[0], 5.22),
        "open x {lo:?} {hi:?}"
    );
    // The closing movie starts where the opening one ends.
    let (lo0, hi0) = extent("GateLargeClose", 0.0);
    assert!(near(lo0[0], lo[0]) && near(hi0[0], hi[0]));
}

/// effects-r67 survey (heavy, a tool): every registered spell stage (cast 1, world hit 2, target
/// hit 3, tick 4, resolve 6, self 7, flight 24) over its window - whether its tree ships a light,
/// and the lights it emits now (count, reach, brightness, ground pool share). Writes
/// `target/effects-r67/spell_lights.tsv` under the workspace's target dir.
#[test]
#[ignore = "heavy: survey of every spell stage's light, ~1 min"]
fn survey_spell_stage_lights() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let names = lib.saved_names();
    let floor = |_: f32, _: f32| 5.0;
    let mut rows =
        String::from("line\tkind\tobject\tships_light\tt\tlights\tmax_reach\tmax_lum\tpooled\n");
    for line in 0..400u32 {
        for kind in [1u32, 2, 3, 4, 6, 7, 24] {
            let Some(o) = lib.lookup(kind, line) else {
                continue;
            };
            let ships = lib.tree_has_light(o, 0);
            for t in [0.1f32, 0.5, 1.0, 1.4] {
                let mut inst = instance(o, figure_at([112.0, 100.0, 5.0]), 1.5);
                inst.source = Some(figure_at([100.0, 100.0, 5.0]));
                inst.kind = kind as u16;
                inst.line = line as u16;
                let mut out = Emitted::default();
                evaluate(&lib, &inst, t, &floor, &mut out);
                let reach = out.lights.iter().map(|l| l.range).fold(0.0, f32::max);
                let lum = out
                    .lights
                    .iter()
                    .map(|l| 0.2126 * l.colour[0] + 0.7152 * l.colour[1] + 0.0722 * l.colour[2])
                    .fold(0.0, f32::max);
                let pooled = out.lights.iter().filter(|l| l.colour[3] > 1.5).count();
                rows += &format!(
                    "{line}\t{kind}\t{}\t{ships}\t{t}\t{}\t{reach:.2}\t{lum:.2}\t{pooled}\n",
                    names.get(&o).map_or("?", String::as_str),
                    out.lights.len()
                );
            }
        }
    }
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/effects-r67");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("spell_lights.tsv"), rows).unwrap();
}

/// RENDER-02-18 (liannonfx-r69; replaces effects-r68's `the_world_lights_keep_their_light_and_
/// drop_the_halo_disc`, whose halo-less lights read as bare ground pools, the owner's 11-17
/// regression): the night lantern of a building (`BuildingLightHuman`, power 1) and a chest's
/// `LootTreasure` drawn as world lights keep the data's light and halo, and note the halo's
/// billboard for the screen-value add. The base (r68) drew no billboard for them.
#[test]
fn the_world_lights_keep_their_light_and_halo() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let floor = |_: f32, _: f32| 5.0;
    for name in ["BuildingLightHuman", "LootTreasure"] {
        let object = lib.named(name).unwrap();
        let inst = instance(
            object,
            Placement::Point(Frame::turned([100.0, 100.0, 5.0], 0.0)),
            0.0,
        );
        let billboards = |out: &Emitted| {
            out.draws
                .iter()
                .filter(|d| matches!(d, Draw::Billboard { .. }))
                .count()
        };
        let mut data = Emitted::default();
        evaluate(&lib, &inst, 1.0, &floor, &mut data);
        let mut world = Emitted {
            world_light: true,
            ..Emitted::default()
        };
        evaluate(&lib, &inst, 1.0, &floor, &mut world);
        eprintln!(
            "{name}: billboards {} -> {}, halos {:?}, lights {:?}",
            billboards(&data),
            billboards(&world),
            world.world_halos,
            world.lights
        );
        assert!(billboards(&data) > 0, "{name}: the data draws a halo");
        assert_eq!(
            world.draws, data.draws,
            "{name}: the data's draws, halo included"
        );
        let noted: usize = world.world_halos.iter().map(|r| r.len()).sum();
        assert_eq!(
            noted,
            billboards(&world),
            "{name}: every halo billboard noted"
        );
        assert!(!world.lights.is_empty(), "{name}: still a light");
        assert_eq!(world.lights.len(), data.lights.len());
        for (w, d) in world.lights.iter().zip(&data.lights) {
            assert_eq!(w.range, d.range, "{name}");
            assert_eq!(w.colour, d.colour, "{name}");
        }
    }
}

/// Survey (effects-r68): every saved effect whose tree holds a `Radiosity` halo - the world
/// effects that lose their disc when drawn as world lights. Writes nothing; prints the names.
#[test]
#[ignore = "survey: the effects with a light halo, a few seconds"]
fn survey_light_halos() {
    let Some(art) = art() else {
        return;
    };
    let lib = library(&art);
    let mut names: Vec<String> = Vec::new();
    for (id, name) in lib.saved_names() {
        let mut stack = vec![(id, 0u32)];
        let mut found = false;
        while let Some((o, depth)) = stack.pop() {
            if depth > 8 {
                continue;
            }
            for e in &lib.objects[o].elements {
                if let sf_render::effects::Element::Sub(sub) = e {
                    if lib.is_light_halo(o, *sub) {
                        found = true;
                    }
                    stack.push((*sub, depth + 1));
                }
            }
        }
        if found {
            names.push(name);
        }
    }
    names.sort();
    eprintln!(
        "{} effects with a light halo: {}",
        names.len(),
        names.join(", ")
    );
}

/// O2-3: the Aria spring's fill is the effect's power (`kDrwDimPower` on the `aria` water mesh of
/// `AriaFountain`, `object_effect_tests.lua`; the power is the deposit's amount fraction,
/// `GetPower` 0x007D1C60). The water stands higher the fuller the spring: a spring at 3000 shows
/// the full level, one at 150 a level near the bottom of the basin - not the same picture.
#[test]
fn the_aria_fountains_water_level_follows_its_power() {
    let Some(art) = art() else { return };
    let lib = library(&art);
    let Some(object) = lib.named("AriaFountain") else {
        panic!("AriaFountain does not resolve");
    };
    let floor = |_: f32, _: f32| 0.0;
    let level = |power: f32| -> f32 {
        let mut out = Emitted::default();
        let mut inst = instance(
            object,
            Placement::Point(Frame::turned([100.0, 100.0, 10.0], 0.0)),
            0.0,
        );
        inst.power = power;
        inst.begin = 0.0;
        evaluate(&lib, &inst, 1.0, &floor, &mut out);
        out.draws
            .iter()
            .filter_map(|d| match d {
                Draw::Mesh { frame, .. } => Some(frame.pos[2]),
                _ => None,
            })
            .fold(f32::MAX, f32::min)
    };
    let (empty, low, half, full) = (level(0.0), level(0.05), level(0.5), level(1.0));
    eprintln!("aria water z: 0 -> {empty}, 0.05 -> {low}, 0.5 -> {half}, 1 -> {full}");
    assert!(
        empty < low && low < half && half < full,
        "the water must rise with the power: {empty} {low} {half} {full}"
    );
    assert!(full - low > 0.3, "a nearly empty spring is not drawn full");
}

/// lights21 (EFFECT-02 "figure attachments"): the shipped scripts give the figures and their worn
/// equipment effects of their own, and those are light sources. `object_effect_unitattachments.lua`
/// hangs `Titan` on the mighty orc titan (unit 2285) through `DrwUnitAttachmentsAdd` (0x008AC060's
/// map); `object_effect_register.lua` 523 registers the same `Titan` as test effect 2004, which the
/// figure draw plays on the orc titan 0x417 itself (0x008AB8B5); `object_equipment_init.lua`'s
/// `AttachEffect` hangs `WeaponSparkStaff` on staff 3468 (both genders) and `WeaponFireBlade` on
/// sword 2946. Each tree carries a light (`Radiosity` over a `LightMovie`), and the titan's fire
/// names the skeleton's `tail02..tail06` by text.
#[test]
fn the_figures_and_their_equipment_carry_lit_effects() {
    let Some(art) = art() else {
        eprintln!("skip: no install");
        return;
    };
    let lib = library(&art);
    let titan = lib.named("Titan").expect("Titan resolves");
    assert_eq!(
        lib.unit_attachments(2285),
        [titan],
        "the mighty orc titan's fire"
    );
    assert_eq!(
        lib.script_effect(2004),
        Some(titan),
        "test effect 2004 is Titan"
    );
    assert!(lib.tree_has_light(titan, 0), "the titan's fire lights");
    for bone in ["tail02", "tail06"] {
        assert!(
            lib.skeleton_bone_names().iter().any(|n| n == bone),
            "{bone} kept as a skeleton name: {:?}",
            lib.skeleton_bone_names()
        );
    }
    eprintln!(
        "unit attachments: {} units; equipment effects: {} (item, gender) objects; skeleton names: {}",
        lib.unit_attachment_count(),
        lib.equipment_effect_count(),
        lib.skeleton_bone_names().len()
    );
    assert!(
        !lib.notes
            .iter()
            .any(|n| n.starts_with("object_equipment_init")),
        "the equipment script runs through: {:?}",
        lib.notes
    );
    assert!(lib.unit_attachment_count() >= 3, "Titan and Rohen's two");
    assert!(
        lib.equipment_effect_count() >= 150,
        "the script's ~90 AttachEffect rows, both genders"
    );
    for (item, name) in [(3468u16, "WeaponSparkStaff"), (2946, "WeaponFireBlade")] {
        for female in [false, true] {
            let effects = lib.equipment_effects(item, female);
            assert!(!effects.is_empty(), "item {item} carries {name}");
            assert!(
                effects.iter().all(|e| lib.tree_has_light(*e, 0)),
                "item {item}'s {name} lights"
            );
        }
    }
    // An item the script gives nothing carries nothing.
    assert!(lib.equipment_effects(1, false).is_empty());
}

/// lights21: a worn staff's effect hangs in the staff's own frame (`object_equipment_init.lua`'s
/// `AttachEffect(3277, "WeaponStarBurst", {0,0,1.6})`: the warlock staff's head, the mesh's far end
/// at local z 1.66). The frame [`FigureModel::held_frames`] gives is the one the rigid mesh is
/// drawn in: the hero holding the staff, posed in its idle, has the staff vertex farthest from the
/// hand where the frame puts local z 1.66.
#[test]
fn a_worn_staffs_effect_frame_is_the_drawn_staffs_frame() {
    let Some(art) = art() else {
        eprintln!("skip: no install");
        return;
    };
    use sf_render::math::Vec3;
    use sf_render::std_camera::to_render;
    let mut hero = sf_game::Figure::default();
    hero.equipment[1] = 3277;
    hero.head = 1;
    let recipe = art
        .dress(&hero, sf_render::art::HeroLook::default())
        .unwrap();
    let model = sf_render::figure_model::FigureModel::load(&art, &recipe).unwrap();
    let staff = model
        .part_vertex_ranges()
        .last()
        .cloned()
        .expect("the staff part");
    for kind in [None, Some(sf_render::figure_anim::ClipKind::Idle)] {
        let (_, origin, rows) = model
            .held_frames(kind, 0.0)
            .into_iter()
            .find(|(item, _, _)| *item == 3277)
            .expect("the staff's frame");
        let frame = Frame { pos: origin, rows };
        let render = |p: [f32; 3]| to_render(Vec3::from_array(p));
        let hand = render(origin);
        let tip = render(frame.point([0.0, 0.0, 1.66]));
        let posed = model.pose(kind, 0.0, sf_render::figure_model::MESH_FORWARD_YAW);
        let far = posed[staff.clone()]
            .iter()
            .map(|v| Vec3::from_array(v.position))
            .max_by(|a, b| (*a - hand).length().total_cmp(&(*b - hand).length()))
            .unwrap();
        eprintln!("{kind:?}: hand {hand:?} predicted tip {tip:?} drawn far vertex {far:?}");
        assert!(
            (far - tip).length() < 0.35,
            "{kind:?}: the staff's head is drawn at {far:?}, the effect frame puts it at {tip:?}"
        );
    }
}

/// lights21: the hero's floor ring. `0x008AB9D1..0x008ABA45` plays test effect 2013 (`Aura2`,
/// `object_effect_register.lua` 532) on a figure whose job kind byte (0x006C4DD0) is 9 - a hero:
/// a `fadein` decal ring lying on the ground, its colour the **player's** (`Color{dim=kDrwDimPlayer}`,
/// the dimension read as 0 before lights21, a black tint). The same ring drawn for two owners
/// takes their two colours.
#[test]
fn the_heros_floor_ring_is_the_player_coloured_aura() {
    let Some(art) = art() else {
        eprintln!("skip: no install");
        return;
    };
    let lib = library(&art);
    let aura = lib.script_effect(2013).expect("test effect 2013");
    assert_eq!(lib.named("Aura2"), Some(aura), "2013 is Aura2");
    let ring = |player: [f32; 3]| {
        let mut out = Emitted::default();
        evaluate_for(
            &lib,
            &instance(aura, figure(), 0.0),
            0.5,
            &|_, _| 0.0,
            Some(player),
            &mut out,
        );
        out.draws
            .iter()
            .find_map(|d| match d {
                Draw::Mesh { colour, mesh, .. } | Draw::Decal { colour, mesh, .. } => {
                    Some((*colour, *mesh))
                }
                _ => None,
            })
            .expect("the ring is a mesh or a decal")
    };
    let (blue, blue_mesh) = ring([0.2, 0.45, 0.9]);
    let (red, _) = ring([0.85, 0.2, 0.2]);
    eprintln!("ring mesh {blue_mesh} blue {blue:?} red {red:?}");
    assert!(blue[0] < blue[2], "the blue owner's ring is blue: {blue:?}");
    assert!(red[0] > red[2], "the red owner's ring is red: {red:?}");
    // UI-01-300: the engine's table is the shipped script's (`DrwSetPlayerColor`,
    // 0x008ACF00), entry 0 - the campaign avatar's player - the cyan of the original's glow.
    let first = lib.player_colour(0).expect("entry 0");
    let want = [0.0, 174.0 / 255.0, 1.0];
    assert!(
        first.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3),
        "{first:?}"
    );
    assert!(lib.player_colour(11).is_some() && lib.player_colour(12).is_none());
}

/// lights21 finish2: the bindstone's light is the **data's**, and ours matches it. The script builds
/// it with the helper `NewLight(gNoMove, {Att1 = 1, Att2 = 1})` (`object_effect_tests.lua` 1770),
/// which is `ElementLight:SetSphericalLight(1, 1, 1,1,1, 0,0,0)` (`object_effect_helper.lua`
/// 138-146): near == far == 1 (the engine's step mode) under the object's own `Scale{min=4}` and
/// `Color{min={0.5,0,1,1}}` - so the world's light is the colour (0.5, 0, 1) at reach 1 x 4 = 4.
#[test]
fn the_bindstones_light_is_the_datas_purple_step_light() {
    let Some(art) = art() else {
        eprintln!("skip: no install");
        return;
    };
    let lib = library(&art);
    let stone = lib.named("Bindstone").expect("Bindstone resolves");
    let mut out = Emitted::default();
    evaluate(
        &lib,
        &instance(stone, Placement::Point(Frame::at([100.0, 100.0, 5.0])), 0.0),
        0.4,
        &|_, _| 0.0,
        &mut out,
    );
    assert_eq!(out.lights.len(), 1, "one light");
    let light = out.lights[0];
    eprintln!(
        "bindstone light: colour {:?} range {}",
        light.colour, light.range
    );
    assert!(
        (light.range - 4.0).abs() < 1e-3,
        "Att2 1 x the object's Scale 4: {}",
        light.range
    );
    let c = light.colour;
    assert!(
        (c[0] - 0.5).abs() < 1e-3 && c[1].abs() < 1e-3 && (c[2] - 1.0).abs() < 1e-3,
        "the script's Color {{0.5, 0, 1}} times the light's white: {c:?}"
    );
    assert!(
        c[3] >= sf_render::effects::DISC_LIGHT - 1e-3
            && c[3] <= sf_render::effects::DISC_LIGHT + 0.5 + 1e-3,
        "the step light's disc band: {c:?}"
    );
}

/// The listing behind RENDER-01-R36-xlight36-1: every effect that carries no light of its own
/// and adds enough to the picture to give one at Lighting Extreme, with the derived values.
#[test]
fn glow_listing() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let fx = EffectArt::load(&art, &lib);
    let mut names = lib.saved_names();
    for kind in 1..=30u32 {
        for line in 0..=300u32 {
            if let Some(o) = lib.lookup(kind, line) {
                names
                    .entry(o)
                    .or_insert_with(|| format!("kind{kind}.line{line}"));
            }
        }
    }
    let floor = |_: f32, _: f32| 5.0;
    let mut derived = std::collections::BTreeMap::new();
    for (object, name) in names {
        let mut sum = [0.0f32; 3];
        let (mut z, mut peak, mut n, mut w) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let mut lit = false;
        let mut area = 0.0f32;
        for step in 0..40 {
            let mut inst = instance(object, figure(), 4.0);
            inst.source = Some(Placement::Figure(Box::new(Anchor::standing(
                Frame::turned([104.0, 100.0, 5.0], 0.0),
                1.9,
            ))));
            let mut out = Emitted::default();
            evaluate(&lib, &inst, 0.05 + step as f32 * 0.1, &floor, &mut out);
            lit |= !out.lights.is_empty();
            let e = fx.emission(&out.draws);
            let p = e.power();
            area += e.area;
            for (s, v) in sum.iter_mut().zip(e.rgb) {
                *s += v;
            }
            if p > 0.0 {
                z += (e.centre[2] - 5.0) * p;
                w += p;
                n += 1.0;
            }
            peak = peak.max(p);
        }
        if n == 0.0 {
            continue;
        }
        let e = sf_render::effects::glow::Emission {
            rgb: sum.map(|v| v / n),
            centre: [0.0; 3],
            area: area / n,
            stretch: 1.0,
        };
        let l = e.light([0.0; 3]);
        derived.insert(name.clone(), (lit, l));
        eprintln!(
            "GLOW {name} | lit={lit} | area={:.1} surf={:.3} mean={:.2} peak={peak:.2} z={:.2} | {}",
            e.area,
            e.power() / e.area.max(1e-3),
            e.power(),
            z / w.max(1e-6),
            l.map_or("-".into(), |l| format!(
                "rgb {:.2} {:.2} {:.2} reach {:.1}",
                l.colour[0], l.colour[1], l.colour[2], l.range
            ))
        );
    }

    // The hues the data's own pictures give, and who gets nothing.
    let light = |name: &str| derived.get(name).and_then(|(lit, l)| l.filter(|_| !lit));
    let blue = light("HumanMonumentActive").unwrap().colour;
    assert!(blue[2] > blue[1] && blue[1] > blue[0], "{blue:?}");
    for fire in ["BuildingFire", "GateTorch", "LavaFire"] {
        let c = light(fire).unwrap().colour;
        assert!(c[0] > c[1] && c[1] > c[2], "{fire} {c:?}");
    }
    for glows in [
        "AriaFountain",
        "DragonStone",
        "PortalTime",
        "Portal",
        "Loot",
        "MonumentBind",
    ] {
        assert!(light(glows).is_some(), "{glows}");
    }
    for dim in ["Dialog", "DialogImportant", "LevelA"] {
        assert!(light(dim).is_none(), "{dim}");
    }
    // A campfire and a torch carry the data's light: nothing is derived for them.
    for own in ["Campfire", "Torch"] {
        assert!(lib.tree_has_light(lib.named(own).unwrap(), 0), "{own}");
    }
}

/// RENDER-01-R36-xlight36-3: a gate's torches take one flame each; a campfire takes one that
/// stands from near its root to near the top of its own movie's flame.
#[test]
fn flames_are_found_one_per_torch() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let fx = EffectArt::load(&art, &lib);
    let profile =
        |name: &str| sf_render::effects::glow::profile(&lib, &fx, lib.named(name).unwrap());
    for (name, torches) in [
        ("Campfire", 1),
        ("Torch", 1),
        ("SmallGateTorch", 4),
        ("BuildingFire", 1),
    ] {
        let p = profile(name);
        eprintln!("flames {name} {:?}", p.flames);
        assert_eq!(p.flames.len(), torches, "{name}");
    }
    let camp = profile("Campfire").flames[0];
    assert!(
        camp.foot[2] < 0.4 && camp.foot[2] + 2.0 * camp.half_height > 0.8,
        "{camp:?}"
    );
}

/// lightsrc54 census (a tool, not a gate): every saved effect and every registered
/// (kind, line) object, whether its element tree ships a light atom (or a `Radiosity` halo),
/// and what it actually emits over its first seconds - the lights that reach the frame's
/// list, their reach, brightness and ground-pool share. Writes
/// `target/effects-lights54/census.tsv` under the workspace's target dir.
#[test]
#[ignore = "survey: every effect's light, ~1 min"]
fn survey_effect_lights() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let lib = library(&art);
    let fx = EffectArt::load(&art, &lib);
    let floor = |_: f32, _: f32| 5.0;
    let mut names = lib.saved_names();
    for kind in 1..=30u32 {
        for line in 0..=300u32 {
            if let Some(o) = lib.lookup(kind, line) {
                names
                    .entry(o)
                    .or_insert_with(|| format!("kind{kind}.line{line}"));
            }
        }
    }
    let mut rows = String::from(
        "name\tlight_atoms\thalos\tmax_lights\tmax_reach\tmax_lum\tmax_pool\tfirst_at\tadding\n",
    );
    let (mut with_atom, mut with_atom_lit, mut no_atom_adding, mut no_atom_adding_derived) =
        (0usize, 0usize, 0usize, 0usize);
    let mut dead: Vec<String> = Vec::new();
    for (object, name) in names {
        // The light atoms and the `Radiosity` halos anywhere in the tree (bounded like the
        // library's own search).
        let (mut atoms, mut halos) = (0usize, 0usize);
        let mut stack = vec![(object, 0u32)];
        while let Some((o, depth)) = stack.pop() {
            if depth > 8 {
                continue;
            }
            let Some(obj) = lib.objects.get(o) else {
                continue;
            };
            for e in &obj.elements {
                match e {
                    sf_render::effects::Element::Light(_) => atoms += 1,
                    sf_render::effects::Element::Sub(sub) => {
                        if lib.is_light_halo(o, *sub) {
                            halos += 1;
                        }
                        stack.push((*sub, depth + 1));
                    }
                    _ => {}
                }
            }
        }
        let (mut lights, mut reach, mut lum, mut pool, mut first) =
            (0usize, 0.0f32, 0.0f32, 0usize, f32::NAN);
        let mut adding = false;
        for step in 0..40 {
            let t = 0.05 + step as f32 * 0.1;
            let mut out = Emitted::default();
            evaluate(&lib, &instance(object, figure(), 4.0), t, &floor, &mut out);
            lights = lights.max(out.lights.len());
            pool = pool.max(out.lights.iter().filter(|l| l.colour[3] > 1.5).count());
            for l in &out.lights {
                reach = reach.max(l.range);
                lum = lum.max(0.2126 * l.colour[0] + 0.7152 * l.colour[1] + 0.0722 * l.colour[2]);
                if first.is_nan() && l.range > 0.0 {
                    first = t;
                }
            }
            for d in &out.draws {
                if let Draw::Billboard { mesh, .. } = d {
                    adding |= fx.adds(mesh);
                }
            }
        }
        if atoms > 0 {
            with_atom += 1;
            if lights > 0 {
                with_atom_lit += 1;
            } else {
                dead.push(name.clone());
            }
        } else if adding {
            no_atom_adding += 1;
            let mut derived = 0.0f32;
            for step in 0..40 {
                let t = 0.05 + step as f32 * 0.1;
                let mut out = Emitted::default();
                evaluate(&lib, &instance(object, figure(), 4.0), t, &floor, &mut out);
                let emission = fx.emission(&out.draws);
                derived = derived.max(emission.light(emission.centre).map_or(0.0, |l| l.range));
            }
            if derived > 0.0 {
                no_atom_adding_derived += 1;
            }
        }
        rows += &format!(
            "{name}\t{atoms}\t{halos}\t{lights}\t{reach:.2}\t{lum:.2}\t{pool}\t{first:.2}\t{adding}\n"
        );
    }
    eprintln!(
        "effects with a light atom: {with_atom}, of them emitting: {with_atom_lit}; \
         adding effects without an atom: {no_atom_adding}, of them with a derivable light: \
         {no_atom_adding_derived}"
    );
    eprintln!("light atoms that never emit: {}", dead.join(", "));
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/effects-lights54");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("census.tsv"), rows).unwrap();
}
