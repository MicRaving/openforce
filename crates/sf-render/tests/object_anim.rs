// SPDX-License-Identifier: GPL-3.0-or-later
//! A moving map object's own mesh clip (RENDER-01-31): the gate, the stone walls and the other
//! objects whose mesh ships a `.bob` of its own name. Skips without `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::Cell;
use sf_render::figure_anim::ClipKind;
use sf_render::figure_model::FigureModel;
use sf_render::math::Vec3;
use sf_render::objects::object_transform;
use sf_render::std_camera::to_render;
use sf_render::Art;
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?;
    let install = PathBuf::from(install);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// A mesh with a skeleton and a clip of its own stem poses: the dark elf food store's crane.
#[test]
fn a_same_stem_mesh_clip_poses_it() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let stems = vec!["building_darkelf_foodstore_crane".to_string()];
    let model = FigureModel::load_object(&art, &stems).expect("the crane ships a clip");
    let duration = model
        .clip_duration(ClipKind::Idle)
        .expect("the clip's length");
    assert!(duration > 0.5, "the crane's clip, got {duration}");
    // The clip poses the mesh: the first and the last frame differ.
    let start = model.pose(Some(ClipKind::Idle), 0.0, 0.0);
    let end = model.pose(Some(ClipKind::Idle), duration * 0.5, 0.0);
    assert_eq!(start.len(), end.len());
    let moved = start
        .iter()
        .zip(&end)
        .filter(|(a, b)| {
            (a.position[0] - b.position[0]).abs() > 0.05
                || (a.position[1] - b.position[1]).abs() > 0.05
                || (a.position[2] - b.position[2]).abs() > 0.05
        })
        .count();
    assert!(
        moved > 20,
        "the crane moves {moved} vertices between its start and middle"
    );
}

/// Every building kind with a moving part (RENDER-01-31) moves something in its loop: the body a
/// placement draws is the looped model, and a model whose pose never changes is a crane that
/// stands still (the owner's round-48 finding).
#[test]
fn every_animated_building_body_moves_in_its_loop() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let library = sf_render::objects::ObjectLibrary::load(&art);
    let mut checked = 0;
    for kind in 0..=u8::MAX {
        let Some(stems) = library.building_anim(kind) else {
            continue;
        };
        let Some(model) = FigureModel::load_object(&art, stems) else {
            eprintln!("building {kind} ({stems:?}) has no model");
            continue;
        };
        let duration = model
            .clip_duration(ClipKind::Idle)
            .unwrap_or_else(|| panic!("building {kind} has no clip"));
        let start = model.pose(Some(ClipKind::Idle), 0.0, 0.0);
        let most = (1..40)
            .map(|i| {
                let posed = model.pose(Some(ClipKind::Idle), duration * i as f32 / 40.0, 0.0);
                start
                    .iter()
                    .zip(&posed)
                    .filter(|(a, b)| {
                        (Vec3::from_array(a.position) - Vec3::from_array(b.position)).length()
                            > 0.02
                    })
                    .count()
            })
            .max()
            .unwrap_or(0);
        let per_stem: Vec<(String, Option<usize>, Option<f32>)> = stems
            .iter()
            .map(|s| {
                let m = FigureModel::load_object(&art, std::slice::from_ref(s));
                (
                    s.clone(),
                    m.as_ref().map(|m| m.mesh.vertices.len()),
                    m.as_ref().and_then(|m| m.clip_duration(ClipKind::Idle)),
                )
            })
            .collect();
        eprintln!(
            "building {kind}: {per_stem:?}, {duration:.2} s, {most} of {} vertices move",
            start.len()
        );
        // The moving parts (the stems that ship their own clip) swing a real share of their
        // vertices: main bound the crane by the `+0x24` byte read as a bone and moved 4 of its
        // 232 vertices (the stone cutter, the least, moves 22 % of its body).
        let moving: usize = per_stem.iter().filter_map(|(_, n, _)| *n).sum();
        assert!(
            most * 10 >= moving,
            "building {kind} ({stems:?}) moves {most} of its {moving} moving-part vertices"
        );
        checked += 1;
    }
    assert!(checked >= 10, "only {checked} animated building kinds");
}

/// A `ChangeObject` to another chest kind takes the **new** kind's state clips (round 48): the
/// scene's state entry for a cell must be the object the cell holds now, not the one it held at
/// the scene build. The two kinds here disagree on the mesh stem, so a stale entry is visible.
#[test]
fn a_replaced_object_takes_the_new_kinds_state_clips() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let library = sf_render::objects::ObjectLibrary::load(&art);
    let cell = Cell::new(132, 260);
    let base = sf_render::objects::object_state_of(&library, 867, cell, 7)
        .expect("kind 867 is a state object");
    assert_eq!(base.mesh, "nature_prop_treasurechest");
    assert_eq!(base.node, 7);
    let other = sf_render::objects::object_state_of(&library, 1011, cell, 7)
        .expect("kind 1011 is a state object");
    assert_eq!(other.mesh, "nature_prop_treasurechest_03");
    assert_ne!(base.mesh, other.mesh);
}

/// A static object mesh ships no clip and gets no model: the animation is the data's, not a rule
/// about objects.
#[test]
fn a_static_object_mesh_has_no_model() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let stems = vec!["building_human_wall_towngate_closed".to_string()];
    assert!(FigureModel::load_object(&art, &stems).is_none());
}

/// The gate's `_open` mesh has a clip (`..._open.bob`) but no skeleton of its own stem: the engine
/// does not animate it (a map object is a static mesh, the leaf moves as an effect), and neither
/// do we - the rotating, glitching gate of the owner's round-37 finding A4.
#[test]
fn a_gate_variant_mesh_is_not_skinned_to_a_stripped_skeleton() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let stems = vec!["building_human_wall_towngate_open".to_string()];
    assert!(FigureModel::load_object(&art, &stems).is_none());
}

/// The install's **state objects** (SCRIPT-02-13): a chest kind ships a `_close` and an `_open`
/// clip on the skeleton of its mesh's base stem. The library finds them from the files (the mesh
/// stems are looks like `nature_prop_treasurechest_03`), and a gate has none.
#[test]
fn the_chest_kinds_carry_the_state_clips_and_gates_do_not() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let library = sf_render::objects::ObjectLibrary::load(&art);
    for kind in [1011u16, 912, 922, 2113] {
        let clips = library
            .state_clips(kind)
            .unwrap_or_else(|| panic!("chest kind {kind} has no state clips"));
        assert_eq!(clips.rig, "nature_prop_treasurechest");
        assert_eq!(clips.open, "nature_prop_treasurechest_open");
    }
    for gate in [2114u16, 2014, 2141, 2162, 2142, 2163, 3071, 3072] {
        assert!(
            library.state_clips(gate).is_none(),
            "gate {gate} is no state object"
        );
    }
}

/// OBJECT-01-11 (round 51, objects-r51): which chest **looks** can take the base chest's lid
/// clip. The rig `nature_prop_treasurechest.bor` (5 bones, 329 skinned-vertex numbers) numbers the
/// 470-vertex base model, so only the looks that **are** that model load with it: the base stem,
/// `_04` and `_06`. The other models - the small `_02` (92 vertices, 34 numbers) and `_03`,
/// `_03_gold`, `_05` (358 vertices, 180 numbers) - ship no `.bob`/`.bor` of their own stem and
/// their numbering belongs to no shipped rig; forced onto the base rig, the `_open` clip moves 164
/// of `_03`'s 358 vertices (the floor included) and stretches an edge 56 times, so it is refused.
/// Greyfell's `_03` chest (kind 1011) therefore stays shut and static when emptied - the owner
/// watched the original: it does not animate it either.
#[test]
fn only_the_looks_that_are_the_base_chest_take_its_lid_clip() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let rig = "nature_prop_treasurechest";
    let open = "nature_prop_treasurechest_open";
    let load = |stem: &str| {
        FigureModel::load_object_clip(&art, &[stem.to_string()], Some(rig), Some(open))
    };
    for stem in [
        rig,
        "nature_prop_treasurechest_04",
        "nature_prop_treasurechest_06",
    ] {
        assert!(
            load(stem).is_some(),
            "{stem} is the base chest's mesh and takes its lid clip"
        );
    }
    for stem in [
        "nature_prop_treasurechest_02",
        "nature_prop_treasurechest_03",
        "nature_prop_treasurechest_03_gold",
        "nature_prop_treasurechest_05",
    ] {
        assert!(
            FigureModel::load_object_clip(&art, &[stem.to_string()], None, None).is_none(),
            "{stem} ships no clip of its own stem"
        );
        assert!(
            load(stem).is_none(),
            "{stem} is another model; the base chest's numbering is not its own"
        );
    }
}

/// A chest's static mesh is the **close clip's end** (so a shut chest needs no posing) and the
/// open clip starts exactly there and ends 0.875 away: the lid plays only on open, one-shot, over
/// the clip's own 2 s.
#[test]
fn a_chest_lid_starts_closed_and_opens_over_its_clip() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let stems = vec!["nature_prop_treasurechest".to_string()];
    let close =
        FigureModel::load_object_clip(&art, &stems, None, Some("nature_prop_treasurechest_close"))
            .expect("the close clip loads");
    let open =
        FigureModel::load_object_clip(&art, &stems, None, Some("nature_prop_treasurechest_open"))
            .expect("the open clip loads");
    let delta = |a: &[sf_render::Vertex], b: &[sf_render::Vertex]| {
        a.iter()
            .zip(b)
            .map(|(x, y)| {
                (x.position[0] - y.position[0])
                    .abs()
                    .max((x.position[1] - y.position[1]).abs())
                    .max((x.position[2] - y.position[2]).abs())
            })
            .fold(0.0f32, f32::max)
    };
    let reference = close.pose(None, 0.0, 0.0);
    let close_duration = close.clip_duration(ClipKind::Idle).expect("close length");
    let open_duration = open.clip_duration(ClipKind::Idle).expect("open length");
    assert!(close_duration > 0.5, "close clip {close_duration} s");
    assert!(open_duration > 1.0, "open clip {open_duration} s");
    let closed = close.pose(Some(ClipKind::Idle), close_duration, 0.0);
    let start = open.pose(Some(ClipKind::Idle), 0.0, 0.0);
    let end = open.pose(Some(ClipKind::Idle), open_duration, 0.0);
    assert!(
        delta(&reference, &closed) < 0.01,
        "the static mesh is the closed pose"
    );
    assert!(
        delta(&closed, &start) < 0.01,
        "the open clip starts at the closed pose"
    );
    let travel = delta(&start, &end);
    assert!(
        travel > 0.5,
        "the lid travels {travel}, expected an opening"
    );
}

/// The connected pieces of a mesh: vertices joined by a triangle or sharing a bind position (the
/// `.msb` splits one corner into several vertices at UV and normal seams).
fn pieces(vertices: &[sf_render::Vertex], indices: &[u32]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..vertices.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let join = |parent: &mut Vec<usize>, a: usize, b: usize| {
        let (ra, rb) = (root(parent, a), root(parent, b));
        if ra != rb {
            parent[ra] = rb;
        }
    };
    for tri in indices.as_chunks::<3>().0 {
        let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if a < vertices.len() && b < vertices.len() && c < vertices.len() {
            join(&mut parent, a, b);
            join(&mut parent, b, c);
        }
    }
    let mut by_position: std::collections::HashMap<[i64; 3], usize> = Default::default();
    for (i, v) in vertices.iter().enumerate() {
        let key = v.position.map(|c| (c * 10_000.0).round() as i64);
        if let Some(&j) = by_position.get(&key) {
            join(&mut parent, i, j);
        } else {
            by_position.insert(key, i);
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for i in 0..vertices.len() {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    groups.into_values().collect()
}

/// The worst shape change of one piece between `rest` and `posed`: the largest change of a
/// pairwise distance, relative to the piece's own size (an isometry gives 0). At most 48 of the
/// piece's vertices are compared, spread evenly over it.
fn piece_distortion(
    rest: &[sf_render::Vertex],
    posed: &[sf_render::Vertex],
    piece: &[usize],
) -> f32 {
    let step = (piece.len() / 48).max(1);
    let sample: Vec<usize> = piece.iter().step_by(step).copied().collect();
    let at = |vs: &[sf_render::Vertex], i: usize| Vec3::from_array(vs[i].position);
    let mut size = 0.0f32;
    let mut worst = 0.0f32;
    for (k, &a) in sample.iter().enumerate() {
        for &b in &sample[k + 1..] {
            let d0 = (at(rest, a) - at(rest, b)).length();
            let d1 = (at(posed, a) - at(posed, b)).length();
            size = size.max(d0);
            worst = worst.max((d1 - d0).abs());
        }
    }
    if size < 1e-4 {
        0.0
    } else {
        worst / size.max(0.05)
    }
}

/// The bones the engine binds each vertex of `stem`'s mesh to, read straight from the files: the
/// vertex's `+0x24` skinned-vertex number and the `.bor` records `[B<b>] [SV0] [V<k>] { I, W }`
/// that name it (VCA_Skin::SetMesh 0x00AD7EC0, the skin load 0x00AD73A0). One sorted bone list per
/// mesh vertex, in the mesh's order.
fn engine_bones(art: &Art, stem: &str, rig: &str) -> Vec<Vec<usize>> {
    let doc =
        sf_assets::MsbDocument::parse(&art.read(&format!("mesh/{stem}.msb")).unwrap()).unwrap();
    let bor =
        sf_assets::BorDocument::parse(&art.read(&format!("animation/{rig}.bor")).unwrap()).unwrap();
    let mut bones_of: std::collections::BTreeMap<u32, std::collections::BTreeSet<usize>> =
        Default::default();
    for (b, bone) in bor.bones().iter().enumerate() {
        for v in &bone.bindings {
            if v.weight > 0.0 {
                bones_of.entry(v.index).or_default().insert(b);
            }
        }
    }
    doc.submeshes
        .iter()
        .flat_map(|s| s.vertices.iter())
        .map(|v| {
            bones_of
                .get(&u32::from_le_bytes(v.bone_indices))
                .map(|s| s.iter().copied().collect())
                .unwrap_or_default()
        })
        .collect()
}

/// The animated objects of the brief and their clips: (mesh stem, rig stem, clip stem).
const ANIMATED: [(&str, &str, &str); 10] = [
    (
        "building_human_foodstore_crane",
        "building_human_foodstore_crane",
        "building_human_foodstore_crane",
    ),
    (
        "building_darkelf_foodstore_crane",
        "building_darkelf_foodstore_crane",
        "building_darkelf_foodstore_crane",
    ),
    (
        "building_human_sawmill_saw",
        "building_human_sawmill_saw",
        "building_human_sawmill_saw",
    ),
    (
        "building_elf_sawmill_saw",
        "building_elf_sawmill_saw",
        "building_elf_sawmill_saw",
    ),
    (
        "building_darkelf_stonemasonhut_saw",
        "building_darkelf_stonemasonhut_saw",
        "building_darkelf_stonemasonhut_saw",
    ),
    (
        "building_human_smeltingworks_ramp",
        "building_human_smeltingworks_ramp",
        "building_human_smeltingworks_ramp",
    ),
    (
        "building_orc_foodstore_box",
        "building_orc_foodstore_box",
        "building_orc_foodstore_box",
    ),
    (
        "building_troll_stone_cutter",
        "building_troll_stone_cutter",
        "building_troll_stone_cutter",
    ),
    (
        "worlditem_poisonplant",
        "worlditem_poisonplant",
        "worlditem_poisonplant",
    ),
    (
        "nature_prop_treasurechest",
        "nature_prop_treasurechest",
        "nature_prop_treasurechest_open",
    ),
];

/// The rigid pieces of every animated object keep their bind shape while the clip plays (the
/// owner's round-48 finding: "the meshes of animated objects distort upon animation").
///
/// A **piece** is a connected part of the mesh (triangles, and the seam copies of one corner). A
/// piece whose every vertex the engine binds to the same single bone (read from the files by
/// [`engine_bones`], not from the model under test) must move as a block: every pairwise distance
/// within 0.1 % of the piece's size at twelve clip times (an isometry). This is what a wrong
/// binding breaks - a rigid board whose vertices land on two bones tears. Pieces the `.bor` itself
/// spans over several bones (a crane's rope between the post and the hook, the saw's belt, the
/// poison plant's stems) stretch in the original as well; they are counted, not judged.
#[test]
fn the_pieces_of_an_animated_object_keep_their_shape() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let mut failures = Vec::new();
    for (stem, rig, clip) in ANIMATED {
        let clip_name = (clip != stem).then_some(clip);
        let model = FigureModel::load_object_clip(&art, &[stem.to_string()], Some(rig), clip_name)
            .unwrap_or_else(|| panic!("{stem} loads as an animated object"));
        let bones = engine_bones(&art, stem, rig);
        assert_eq!(
            bones.len(),
            model.mesh.vertices.len(),
            "{stem}: one entry per vertex"
        );
        assert!(
            bones.iter().all(|b| !b.is_empty()),
            "{stem}: the engine binds every vertex (SetMesh refuses an unbound one)"
        );
        let duration = model.clip_duration(ClipKind::Idle).expect("a clip");
        let rest = model.pose(Some(ClipKind::Idle), 0.0, 0.0);
        let groups = pieces(&model.mesh.vertices, &model.mesh.indices);
        let rigid: Vec<&Vec<usize>> = groups
            .iter()
            .filter(|g| g.len() >= 3)
            .filter(|g| {
                let first = &bones[g[0]];
                first.len() == 1 && g.iter().all(|&i| bones[i] == *first)
            })
            .collect();
        let spanning = groups.iter().filter(|g| g.len() >= 3).count() - rigid.len();
        let mut worst = (0.0f32, 0usize, 0.0f32);
        let mut moved = 0.0f32;
        for step in 1..=12 {
            let t = duration * step as f32 / 12.0;
            let posed = model.pose(Some(ClipKind::Idle), t, 0.0);
            for (a, b) in rest.iter().zip(&posed) {
                moved = moved
                    .max((Vec3::from_array(a.position) - Vec3::from_array(b.position)).length());
            }
            for g in &rigid {
                let d = piece_distortion(&rest, &posed, g);
                if d > worst.0 {
                    worst = (d, g.len(), t);
                }
            }
        }
        eprintln!(
            "{stem}: {} rigid pieces, worst {:.5} of its size ({} vertices, {:.2} s); {spanning} \
             pieces span bones; the clip moves a vertex up to {moved:.2}",
            rigid.len(),
            worst.0,
            worst.1,
            worst.2
        );
        assert!(moved > 0.05, "{stem}: the clip moves nothing");
        if worst.0 > 1e-3 {
            failures.push((stem, worst));
        }
    }
    assert!(
        failures.is_empty(),
        "rigid pieces that change shape: {failures:?}"
    );
}

/// The monument banner is cloth: its 19 bones bend it, so no piece of it is rigid. What must
/// hold is that it does not tear: no triangle edge grows to more than twice or shrinks to less
/// than half its bind length anywhere in the claim clip.
#[test]
fn the_banner_bends_without_tearing() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let banner = sf_render::monument::BannerModel::load(&art, "building_human_monument_flag_grey")
        .expect("the human banner loads");
    let rest = banner.pose(0.0);
    let mut worst = 1.0f32;
    for step in 1..=24 {
        let posed = banner.pose(3.0 * step as f32 / 24.0);
        for tri in banner.mesh.indices.as_chunks::<3>().0 {
            for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                let (a, b) = (a as usize, b as usize);
                let d0 = (Vec3::from_array(rest[a].position) - Vec3::from_array(rest[b].position))
                    .length();
                if d0 < 1e-3 {
                    continue;
                }
                let d1 = (Vec3::from_array(posed[a].position)
                    - Vec3::from_array(posed[b].position))
                .length();
                let r = d1 / d0;
                if (r - 1.0).abs() > (worst - 1.0).abs() {
                    worst = r;
                }
            }
        }
    }
    eprintln!("banner: the worst edge is {worst:.3} of its bind length");
    assert!(
        (0.5..=2.0).contains(&worst),
        "a banner edge stretches to {worst:.3}"
    );
}

/// RND-04 (RENDER-04, the one wind): a monument banner answers the wind. With the wind's push
/// the hem (the banner's low edge) sails downwind while the pole's top stays, a calm wind leaves
/// the clip exactly as it was, and the push follows the wind's direction.
#[test]
fn the_banner_answers_the_wind() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let banner = sf_render::monument::BannerModel::load(&art, "building_human_monument_flag_grey")
        .expect("the human banner loads");
    let t = 0.7;
    let clip = banner.pose(t);
    let calm = banner.pose_wind(t, [1.0, 0.0], 0.0);
    for (a, b) in clip.iter().zip(&calm) {
        assert_eq!(a.position, b.position, "calm air changes nothing");
    }
    let heights = clip.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| {
        (lo.min(v.position[1]), hi.max(v.position[1]))
    });
    let (lo, hi) = heights;
    let band = (hi - lo).max(0.05);
    let sail = |wind: [f32; 2], speed: f32| {
        let posed = banner.pose_wind(t, wind, speed);
        let mut hem = 0.0f32;
        let mut top = 0.0f32;
        for (a, b) in clip.iter().zip(&posed) {
            let d = (b.position[0] - a.position[0]) * wind[0]
                + (b.position[2] - a.position[2]) * wind[1];
            if a.position[1] < lo + 0.25 * band {
                hem = hem.max(d);
            }
            if a.position[1] > hi - 0.25 * band {
                top = top.max(d.abs());
            }
        }
        (hem, top)
    };
    let (hem, top) = sail([1.0, 0.0], 20.0);
    eprintln!("banner: the hem sails {hem:.3}, the pole top {top:.3} at 20 u/s");
    assert!(hem > 0.1, "the hem does not sail: {hem}");
    assert!(
        top < hem * 0.5,
        "the pole's top moves as much as the hem: {top}"
    );
    // The push follows the wind: the opposite wind carries the hem the other way.
    let (back, _) = sail([-1.0, 0.0], 20.0);
    assert!(back > 0.1, "the opposite wind sails the hem back: {back}");
    // Weak air moves it less than strong air.
    let (light, _) = sail([1.0, 0.0], 5.0);
    assert!(light < hem, "a light wind sails less: {light} vs {hem}");
}

/// The rally point flag (RTS-01-43) loads as a `.bor`-weighted skin with its own clip, waves (the/// pose changes over the 10 s loop) and does not tear.
#[test]
fn the_rally_flag_loads_waves_and_holds_together() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let flag =
        sf_render::monument::BannerModel::load_rally_flag(&art).expect("the rally flag loads");
    assert!(!flag.mesh.vertices.is_empty());
    let rest = flag.pose(0.0);
    let mut moved = 0.0f32;
    let mut worst = 1.0f32;
    for step in 1..=40 {
        let posed = flag.pose(10.0 * step as f32 / 40.0);
        for (a, b) in rest.iter().zip(&posed) {
            moved =
                moved.max((Vec3::from_array(a.position) - Vec3::from_array(b.position)).length());
        }
        for tri in flag.mesh.indices.as_chunks::<3>().0 {
            for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                let (a, b) = (a as usize, b as usize);
                let d0 = (Vec3::from_array(rest[a].position) - Vec3::from_array(rest[b].position))
                    .length();
                if d0 < 1e-3 {
                    continue;
                }
                let d1 = (Vec3::from_array(posed[a].position)
                    - Vec3::from_array(posed[b].position))
                .length();
                let r = d1 / d0;
                if (r - 1.0).abs() > (worst - 1.0).abs() {
                    worst = r;
                }
            }
        }
    }
    eprintln!("rally flag: moves up to {moved:.3}, worst edge {worst:.3}");
    assert!(moved > 0.01, "the rally flag does not wave");
    assert!(
        (0.5..=2.0).contains(&worst),
        "a flag edge stretches to {worst:.3}"
    );
}

/// The opened chest is posed on **its own** vertex list (round 48, objectr2-r48): with HD models
/// on, the scene draws a refined chest whose vertices are not the shipped ones, and the pose
/// written over it shattered the chest (`objhd_r48` capture `10_chest_lid_mid`). The instance a
/// state object is opened with takes the model's vertices and triangles and the drawn mesh's
/// materials; a drawn mesh that does not split into the same submeshes is not posed at all.
#[test]
fn an_opened_chest_is_posed_on_its_own_vertices() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let stem = "nature_prop_treasurechest";
    let model = FigureModel::load_object_clip(
        &art,
        &[stem.to_string()],
        None,
        Some("nature_prop_treasurechest_open"),
    )
    .expect("the chest's open clip loads");
    // A stand-in for a refined drawn mesh: the same submeshes on other materials, with another
    // vertex list (a third more vertices, as a subdivision gives).
    let mut drawn = model.mesh.clone();
    for (i, sm) in drawn.submeshes.iter_mut().enumerate() {
        sm.material = 40 + i;
    }
    let extra = drawn.vertices.len() / 3;
    drawn
        .vertices
        .extend(std::iter::repeat_n(model.mesh.vertices[0], extra));
    let instance = sf_render::live::posable_instance(&drawn, &model).expect("the chest is posable");
    assert_eq!(instance.vertices.len(), model.mesh.vertices.len());
    assert_eq!(instance.indices, model.mesh.indices);
    for (i, sm) in instance.submeshes.iter().enumerate() {
        assert_eq!(sm.material, 40 + i, "the drawn mesh's materials");
    }
    // The pose at any clip time fits the instance one for one.
    let duration = model.clip_duration(ClipKind::Idle).unwrap();
    assert_eq!(
        model.pose(Some(ClipKind::Idle), duration * 0.5, 0.0).len(),
        instance.vertices.len()
    );
    // And a drawn mesh with other elements than the model is not posed.
    let mut other = drawn.clone();
    other.submeshes.push(other.submeshes[0]);
    assert!(sf_render::live::posable_instance(&other, &model).is_none());
    // With the owner's refined chest, when the folder has one: it really is another list. The HD
    // switch is process-wide, so it is held under the file's lock and switched off again before
    // the lock is released (a parallel test would otherwise load the refined meshes).
    sf_render::hd_models::set_hd_models(true);
    let doc =
        sf_assets::MsbDocument::parse(&art.read(&format!("mesh/{stem}.msb")).unwrap()).unwrap();
    let refined = sf_render::hd_models::static_mesh(stem, &doc);
    sf_render::hd_models::set_hd_models(false);
    if let Some(hd) = refined {
        eprintln!(
            "refined chest: {} vertices against the shipped {}",
            hd.vertices.len(),
            model.mesh.vertices.len()
        );
        assert_ne!(hd.vertices.len(), model.mesh.vertices.len());
    }
}

/// The lock over the process-wide HD-model switch: a test that turns it on holds it, and a test
/// that must read the shipped meshes holds it too, so the two never overlap.
fn hd_switch() -> std::sync::MutexGuard<'static, ()> {
    static HD_SWITCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
    HD_SWITCH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The placement a posed object is drawn at: a cell with a ground height and a non-zero angle, so
/// a turn baked into the pose instead of the node cannot cancel out.
fn a_placement() -> sf_render::math::Mat4 {
    object_transform(Cell::new(311, 208), 0.42, 37)
}

/// Whether every vertex of `posed` sits on the static mesh `model.mesh` in the same renderer space,
/// once both are placed by the object's node transform. Returns the worst gap and its vertex.
fn placed_gap(model: &FigureModel, posed: &[sf_render::Vertex]) -> (f32, usize) {
    let node = a_placement();
    let mut worst = (0.0f32, 0usize);
    for (i, (stat, pos)) in model.mesh.vertices.iter().zip(posed).enumerate() {
        let a = node.transform_point(to_render(Vec3::from_array(stat.position)));
        let b = node.transform_point(Vec3::from_array(pos.position));
        let gap = (a - b).length();
        if gap > worst.0 {
            worst = (gap, i);
        }
    }
    worst
}

/// The share of `rest`'s vertices that `posed` leaves within 15 cm of horizontally (the body of an
/// object whose clip swings one part, and a quarter-turned pose moves all of them).
///
/// Only the **lower half** of the object (by renderer height) is counted: the moving part of a
/// chest (the lid), a crane (the jib) or a saw sits above its footing, and a whole-object turn
/// moves the footing as well.
fn still_share(rest: &[sf_render::Vertex], posed: &[sf_render::Vertex]) -> f32 {
    let mut heights: Vec<f32> = rest.iter().map(|v| v.position[1]).collect();
    heights.sort_by(f32::total_cmp);
    let median = heights.get(heights.len() / 2).copied().unwrap_or(0.0);
    let mut still = 0usize;
    let mut counted = 0usize;
    for (a, b) in rest.iter().zip(posed) {
        if a.position[1] > median {
            continue;
        }
        counted += 1;
        let dx = b.position[0] - a.position[0];
        let dz = b.position[2] - a.position[2];
        if (dx * dx + dz * dz).sqrt() < 0.15 {
            still += 1;
        }
    }
    if counted == 0 {
        0.0
    } else {
        still as f32 / counted as f32
    }
}

/// RENDER-01-31 (round 48): an object's own clip plays **in the object's frame**. At clip time 0
/// the pose is the object's static mesh — its `.msb` vertices in the renderer's space, which is
/// exactly what the static path draws (a z-up game mesh turned into the renderer's y-up, no
/// further turn). The pose therefore carries no figure facing: the `MESH_FORWARD_YAW` correction
/// belongs to figures, whose meshes are authored facing north, and an object that took it turned a
/// quarter turn as soon as a clip played (the owner's round-48 finding: "animating objects still
/// turns the whole object while the animation is played").
///
/// Drawn under its node transform, the posed object is the static object, at any placement angle:
/// the chest whose lid opens, a crane drawn as a map object, and a building body whose saw loops.
/// A gate has no animated mesh at all (round 47: no gate type carries table 2050's `Flags` 0x80,
/// and neither `_open` variant binds to a same-stem skeleton), so its drawn mesh is static either
/// way; the monument banner poses in renderer space already (`monument.rs`).
#[test]
fn a_posed_object_at_clip_start_is_its_static_mesh() {
    let _hd = hd_switch();
    let Some(art) = art() else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let mut posed_kinds = 0;
    // A chest's open clip: the lid's start is the shut chest the static path draws.
    let library = sf_render::objects::ObjectLibrary::load(&art);
    // Kind 867 is drawn with the rig's own mesh (`nature_prop_treasurechest`), whose skinned-vertex
    // numbers the `.bor` binds one for one. Greyfell's chest (1011) is the `_03` mesh, another
    // model with its own numbering (0..179 against the rig's 329): no rig binds it, so it gets no
    // model and stays the static chest (round 48).
    let other = library
        .state_clips(1011)
        .expect("chest kind 1011 is a state object");
    assert_eq!(other.mesh, "nature_prop_treasurechest_03");
    assert!(
        FigureModel::load_object_clip(
            &art,
            std::slice::from_ref(&other.mesh),
            Some(&other.rig),
            Some(&other.open),
        )
        .is_none(),
        "the _03 chest is bound to a rig whose numbers are not its own"
    );
    let chest = library
        .state_clips(867)
        .expect("chest kind 867 is a state object");
    assert_eq!(chest.mesh, "nature_prop_treasurechest");
    let model = FigureModel::load_object_clip(
        &art,
        std::slice::from_ref(&chest.mesh),
        Some(&chest.rig),
        Some(&chest.open),
    )
    .expect("the chest's open clip loads");
    let start = model.pose(Some(ClipKind::Idle), 0.0, 0.0);
    let (gap, at) = placed_gap(&model, &start);
    assert!(
        gap < 0.01,
        "the chest at clip time 0 is {gap:.3} away from its static mesh (vertex {at})"
    );
    // And while the clip plays only the lid moves: the chest's own body keeps its place. A quarter
    // turn of the pose (the round-48 bug) moves every vertex at the chest's radius, so this is what
    // separates "the lid swings" from "the whole chest spins".
    let duration = model
        .clip_duration(ClipKind::Idle)
        .expect("the chest clip's length");
    for at in [duration * 0.5, duration] {
        let held = still_share(&start, &model.pose(Some(ClipKind::Idle), at, 0.0));
        assert!(
            held > 0.8,
            "at {at:.1} s only {:.0} % of the chest's vertices are still - the pose turns the box",
            held * 100.0
        );
    }
    posed_kinds += 1;
    // A crane drawn as a map object (kind 2707's drawable) and a building body with a saw.
    let crane = library
        .object(2707)
        .expect("object kind 2707 has a row")
        .meshes
        .clone();
    let crane = FigureModel::load_object(&art, &crane).expect("the crane's body ships a clip");
    let (gap, at) = placed_gap(&crane, &crane.pose(Some(ClipKind::Idle), 0.0, 0.0));
    assert!(
        gap < 0.01,
        "the crane object at clip time 0 is {gap:.3} away from its static mesh (vertex {at})"
    );
    posed_kinds += 1;
    let building = library
        .building_anim(8)
        .expect("the human foodstore has a moving part")
        .to_vec();
    let building = FigureModel::load_object(&art, &building).expect("the foodstore loads");
    let rest = building.pose(Some(ClipKind::Idle), 0.0, 0.0);
    let (gap, at) = placed_gap(&building, &rest);
    assert!(
        gap < 0.01,
        "the building body at clip time 0 is {gap:.3} away from its static mesh (vertex {at})"
    );
    let turned = building
        .clip_duration(ClipKind::Idle)
        .expect("the building clip's length")
        * 0.5;
    let held = still_share(&rest, &building.pose(Some(ClipKind::Idle), turned, 0.0));
    assert!(
        held > 0.8,
        "mid-loop only {:.0} % of the foodstore's vertices are still - the pose turns the house",
        held * 100.0
    );
    posed_kinds += 1;
    // The GPU path poses with the same turn (`skin_pose`); an object's turn is the identity.
    let pose = crane
        .skin_pose(
            Some((ClipKind::Idle, 0.5)),
            None,
            0.0,
            None,
            Default::default(),
        )
        .expect("the crane is skinable on the GPU");
    let (sin, cos) = pose.turn;
    assert!(
        sin.abs() < 1e-5 && (cos - 1.0).abs() < 1e-5,
        "the GPU pose turns the object by ({sin}, {cos}) - it must not turn it at all"
    );
    posed_kinds += 1;
    // The monument banner poses in renderer space already: its claim clip's start is its mesh.
    let banner = sf_render::monument::BannerModel::load(&art, "building_human_monument_flag_grey")
        .expect("the human banner loads");
    let posed = banner.pose(0.0);
    let mut worst = (0.0f32, 0usize);
    for (i, (stat, pos)) in banner.mesh.vertices.iter().zip(&posed).enumerate() {
        let gap = (Vec3::from_array(stat.position) - Vec3::from_array(pos.position)).length();
        if gap > worst.0 {
            worst = (gap, i);
        }
    }
    assert!(
        worst.0 < 0.01,
        "the banner at clip time 0 is {:.3} away from its mesh (vertex {})",
        worst.0,
        worst.1
    );
    posed_kinds += 1;
    assert_eq!(posed_kinds, 5);
}

/// O5-29: every chest kind of the data (an object id with rows in chunk 2065) is surveyed: its
/// look, whether the lid clip can play on it. The looks that ARE the base chest model (the base
/// stem, `_04`, `_06`) open; the others (`_02`, `_03`, `_03_gold`, `_05`) have no skeleton of
/// their own and the shipped rig does not number their vertices, so they stay shut as in the
/// original (OBJECT-01-11). The survey is printed (`--nocapture`) and the split is asserted from
/// the data: no chest kind may fall in neither class, and every look that takes the clip must
/// load it (no refused chest with a clip that would play).
#[test]
fn every_chest_kind_of_the_data_opens_or_is_listed_as_having_no_open_animation() {
    let _hd = hd_switch();
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
        eprintln!("skipped: no SPELLFORCE_INSTALL");
        return;
    };
    let install = PathBuf::from(install);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let Some(art) = art() else {
        return;
    };
    let catalog = sf_game::LootCatalog::from_database(&db);
    let library = sf_render::objects::ObjectLibrary::load(&art);
    let rig = "nature_prop_treasurechest";
    let open = "nature_prop_treasurechest_open";
    let (mut opens, mut shut) = (Vec::new(), Vec::new());
    for kind in 0..=u16::MAX {
        if catalog.object_slots(kind).is_empty() {
            continue;
        }
        let Some(row) = library.object(kind) else {
            shut.push((kind, "no object row".to_string()));
            continue;
        };
        let stem = row.meshes.first().cloned().unwrap_or_default();
        let clips = library.state_clips(kind).is_some();
        let plays =
            FigureModel::load_object_clip(&art, std::slice::from_ref(&stem), Some(rig), Some(open))
                .is_some();
        eprintln!("chest kind {kind}: look {stem}, state clips {clips}, lid plays {plays}");
        if plays {
            opens.push((kind, stem));
        } else {
            shut.push((kind, stem));
        }
    }
    eprintln!("opening: {opens:?}\nno open animation: {shut:?}");
    assert!(!opens.is_empty());
    for (kind, stem) in &opens {
        assert!(
            library.state_clips(*kind).is_some(),
            "chest {kind} ({stem}) can play the lid but the library hands the scene no clip"
        );
    }
}
