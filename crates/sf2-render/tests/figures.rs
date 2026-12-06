// SPDX-License-Identifier: GPL-3.0-or-later
//! Figures over the Gold install (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-FIGURE`): every unit of
//! the base database builds a look and its textures, the skinner's rule reproduces `sf2-assets`'
//! own skinning, rigid parts stay on their bones and the team colour table is whole. Skips without
//! `SPELLFORCE2_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    dead_code
)]

#[path = "common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet};

use sf2_assets::draw::ModelData;
use sf2_assets::figure::{Figure, Pose};
use sf2_assets::math;
use sf2_render::model::{FigureLibrary, Look, Motion};
use sf2_render::team::Palette;
use sf2_render::Sf2Basis;
use sf_render::Vec3;

/// The skinner's turn is the identity for the way a figure already faces.
const UNTURNED: (f32, f32) = (0.0, -1.0);

#[test]
fn the_team_colour_table_has_the_number_of_colours_it_declares() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let table = common::team_colours(&common::mount(&install));
    eprintln!(
        "{} colours (declared {}), emissive {}",
        table.len(),
        table.declared,
        table.emissive
    );
    assert_eq!(table.len(), table.declared as usize);
    assert_eq!(table.colour(0, Palette::Rts), Some([0x26, 0x6C, 0xCB]));
}

#[test]
fn every_unit_of_the_base_database_builds_a_look() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    let read = |path: &str| mount.read(path).ok();
    let mut library = FigureLibrary::new(common::team_colours(&mount), Palette::Rts);
    let mut built: BTreeMap<u16, usize> = BTreeMap::new();
    let mut refused: BTreeMap<u16, Vec<String>> = BTreeMap::new();
    let mut looks = BTreeSet::new();
    let (mut with_idle, mut hidden) = (0usize, 0usize);
    for unit in common::units(&mount) {
        if unit.parts.body.is_none() {
            continue;
        }
        let name = format!("{} '{}'", unit.parts.id, unit.parts.name);
        let look = match library.look(&read, &unit.parts, &unit.figure) {
            Ok(look) => look,
            Err(error) => {
                refused
                    .entry(unit.chunk)
                    .or_default()
                    .push(format!("{name}: {error}"));
                continue;
            }
        };
        *built.entry(unit.chunk).or_default() += 1;
        if !looks.insert(look.key().clone()) {
            continue;
        }
        hidden += look.notes().len();
        for note in look.notes() {
            eprintln!("  {name}: {note}");
        }
        if let Some(clip) = look.idle_clip(&read, None).unwrap() {
            with_idle += 1;
            let binding = look.bind(&clip);
            let pose = look.pose(
                Some(Motion {
                    clip: &clip,
                    binding: &binding,
                    t: 0.0,
                    looping: true,
                }),
                UNTURNED,
                1.0,
            );
            assert!(
                pose.palette.iter().all(|m| m.is_finite()),
                "{name}: a pose that is not a number"
            );
        }
        library.materials(&read, &look, Some(0)).unwrap();
    }
    for note in library.notes() {
        eprintln!("  {note}");
    }
    for (chunk, list) in &refused {
        for line in list {
            eprintln!("  refused {chunk} {line}");
        }
    }
    eprintln!(
        "units built {built:?}, refused {:?}, distinct looks {}, with an idle clip {with_idle}, \
         look notes {hidden}, textures {} ({} MB)",
        refused
            .iter()
            .map(|(c, l)| (*c, l.len()))
            .collect::<BTreeMap<_, _>>(),
        looks.len(),
        library.textures().len(),
        library.textures().bytes() / (1 << 20)
    );
    assert!(refused.is_empty(), "a unit does not build");
    assert!(built[&9006] >= 60 && built[&9005] >= 200);
}

/// The first look of the database's units that `want` accepts.
fn find_look(
    mount: &sf2_pak::Mount,
    mut want: impl FnMut(&common::Unit, &Look) -> bool,
) -> Option<Look> {
    let read = |path: &str| mount.read(path).ok();
    common::units(mount).into_iter().find_map(|unit| {
        let look = Look::load(&read, &unit.parts, &unit.figure).ok()?;
        want(&unit, &look).then_some(look)
    })
}

/// `sf2-assets`' own skinning of the body at the same moment, against the skinner's CPU rule on
/// the converted palette: the transpose, `B M B`, the weights and the pose indices.
fn assert_body_equals_assets(look: &Look, mount: &sf2_pak::Mount, t: f32) -> usize {
    let read = |path: &str| mount.read(path).ok();
    let clip = look.idle_clip(&read, None).unwrap().expect("an idle clip");
    let binding = look.bind(&clip);
    let pose = look.pose(
        Some(Motion {
            clip: &clip,
            binding: &binding,
            t,
            looping: true,
        }),
        UNTURNED,
        1.0,
    );
    let drawn = pose.cpu_vertices();
    let figure: &Figure = look.body().expect("a body");
    let posed: Pose = figure.pose(Some(&clip), t * clip.duration, true);
    let matrices = figure.skin_matrices(&posed);
    let body = ModelData::from_figure("body", figure);
    let mut moved = 0;
    for (i, position) in body.positions.iter().enumerate() {
        let skin = figure.skin_for_position(*position).expect("a skin entry");
        let want = Pose::skin_position(&matrices, skin, *position);
        let got = drawn[i].position;
        for axis in 0..3 {
            assert!(
                (got[axis] - want[axis]).abs() < 1e-4,
                "{} vertex {i}: {got:?} vs {want:?}",
                look.key().body
            );
        }
        if (0..3).any(|a| (want[a] - position[a]).abs() > 1e-2) {
            moved += 1;
        }
    }
    moved
}

#[test]
fn the_converted_palette_reproduces_sf2_skinning() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    let read = |path: &str| mount.read(path).ok();
    let idle = |look: &Look| look.idle_clip(&read, None).ok().flatten().is_some();
    // The guard, a version-3 skeleton and a figure in the older `srrd` container.
    let guard = find_look(&mount, |u, l| {
        u.parts.id == 81 && u.chunk == 9006 && idle(l)
    })
    .expect("the guard");
    let three = find_look(&mount, |_, l| {
        l.body().is_some_and(|f| f.skeleton.version == 3) && idle(l)
    })
    .expect("a version-3 skeleton");
    let srrd = find_look(&mount, |_, l| {
        read(&format!("{}.drs", l.key().body)).is_some_and(|b| sf2_assets::srrd::Srrd::is_srrd(&b))
            && idle(l)
    })
    .expect("an srrd figure");
    for look in [guard, three, srrd] {
        let moved = assert_body_equals_assets(&look, &mount, 0.4);
        eprintln!(
            "{}: skeleton version {}, {} vertices moved from the bind pose",
            look.key().body,
            look.body().unwrap().skeleton.version,
            moved
        );
        assert!(moved > 20);
    }
}

/// The guard's sword (a rigid part) keeps its origin on the posed palm bone, through the palette.
#[test]
fn a_rigid_part_stays_on_its_bone_through_the_palette() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    let read = |path: &str| mount.read(path).ok();
    let look = find_look(&mount, |u, _| u.parts.id == 81 && u.chunk == 9006).expect("the guard");
    assert_eq!(look.part_count(), 3, "body, sword, shield");
    assert!(look.notes().is_empty(), "{:?}", look.notes());
    let set = look.animation_set().expect("a set");
    let figure = look.body().unwrap();
    let clip = look.idle_clip(&read, Some(0)).unwrap().expect("an idle");
    let binding = look.bind(&clip);
    for t in [0.0f32, 0.25, 0.5, 0.75] {
        let pose = look.pose(
            Some(Motion {
                clip: &clip,
                binding: &binding,
                t,
                looping: true,
            }),
            UNTURNED,
            1.0,
        );
        let posed = figure.pose(Some(&clip), t * clip.duration, true);
        for (part, slot) in [(1usize, "RightHand"), (2, "Shield")] {
            let bone = figure
                .skeleton
                .pose_by_name(set.slot_bone(slot).expect("a bone"))
                .expect("the bone is in the skeleton");
            let matrix = pose.palette[pose.parts[part].palette as usize];
            let origin = matrix.transform_point(Vec3::ZERO).to_array();
            let want = math::transform_point(posed.bone(bone).unwrap(), [0.0; 3]);
            let gap = (0..3)
                .map(|a| (Sf2Basis::skin_input(want)[a] - origin[a]).powi(2))
                .sum::<f32>()
                .sqrt();
            assert!(gap < 1e-4, "{slot} at {t}: {gap}");
        }
    }
}

/// Buildings are rigid files; M2 draws each one's `_main` file (`SF2-RENDER-RIGID`).
#[test]
fn every_building_main_file_builds_a_rigid_look() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let mount = common::mount(&install);
    let read = |path: &str| mount.read(path).ok();
    let mains: BTreeSet<String> = mount
        .keys()
        .into_iter()
        .map(|key| key.to_ascii_lowercase().replace('\\', "/"))
        .filter(|key| key.starts_with("base/gfx/buildings/"))
        .filter_map(|key| {
            key.strip_suffix("_main.drs")
                .map(|stem| format!("{stem}_main"))
        })
        .collect();
    let mut library = FigureLibrary::new(common::team_colours(&mount), Palette::Rts);
    let mut failed = Vec::new();
    let mut vertices = 0usize;
    for main in &mains {
        let built = library
            .rigid_look(&read, std::slice::from_ref(main))
            .and_then(|look| {
                vertices += look.vertex_count();
                library.materials(&read, &look, Some(0))
            });
        if let Err(error) = built {
            failed.push(format!("{main}: {error}"));
        }
    }
    for line in failed.iter().chain(library.notes()) {
        eprintln!("  {line}");
    }
    eprintln!(
        "{} building main files, {} failed, {vertices} vertices, textures {} ({} MB)",
        mains.len(),
        failed.len(),
        library.textures().len(),
        library.textures().bytes() / (1 << 20)
    );
    assert!(mains.len() > 20);
    assert!(failed.is_empty());
}
