// SPDX-License-Identifier: GPL-3.0-or-later
//! Skeleton hierarchy and skinning tests with teeth (D19, `docs/PARITY.md` §4).
//!
//! The two rules these rest on are measurements, re-measured in `tests/` and recorded in
//! `evidence/wave-n-11-textures-skinning.md`:
//!
//! 1. the `.bor` `F` record is the **parent bone index** (`-1` = root) and the reference pose is
//!    **local** to the parent, so a bone's world transform is its parent's world transform times
//!    its own local one;
//! 2. therefore skinning composes down that tree, and a child inherits its parent's motion.
//!
//! Every test here runs without a GPU; the corpus tests skip when `SPELLFORCE_CORPUS` is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::anim::{LocalPose, Pose};
use sf_render::math::{Quat, Vec3};
use sf_render::scene::{Mesh, Skeleton, SkeletonBone, SkinVertex, SubMeshRange, Vertex};

fn bone(index: usize, parent: Option<usize>, position: Vec3, rotation: Quat) -> SkeletonBone {
    SkeletonBone {
        index,
        name: format!("bone{index}"),
        id: Some(index as u32),
        parent,
        reference_position: position,
        reference_rotation: rotation,
    }
}

/// `B0` at the origin, `B1` one unit along +x from `B0`, `B2` one unit along +y from `B1`.
fn chain_skeleton() -> Skeleton {
    Skeleton {
        bones: vec![
            bone(0, None, Vec3::ZERO, Quat::IDENTITY),
            bone(1, Some(0), Vec3::new(1.0, 0.0, 0.0), Quat::IDENTITY),
            bone(2, Some(1), Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY),
        ],
    }
}

/// A one-vertex mesh bound entirely to `bone`.
fn vertex_bound_to(name: &str, position: Vec3, bone: u32) -> Mesh {
    Mesh {
        name: name.to_string(),
        vertices: vec![Vertex {
            position: position.to_array(),
            normal: Vec3::Y.to_array(),
            uv: [0.0, 0.0],
        }],
        indices: vec![0],
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: 1,
            material: 0,
        }],
        skin: Some(vec![SkinVertex {
            bone: [bone, 0, 0, 0],
            weight: [1.0, 0.0, 0.0, 0.0],
        }]),
    }
}

fn identity_pose(count: usize) -> Pose {
    Pose {
        bones: vec![LocalPose::IDENTITY; count],
    }
}

/// The reference composition: `B1`'s world transform is `B0`'s times its own local one.
#[test]
fn the_reference_composes_down_the_parent_chain() {
    let skeleton = chain_skeleton();
    assert!(skeleton.is_forest());
    assert_eq!(skeleton.parents(), vec![None, Some(0), Some(1)]);

    let world = skeleton.world_reference();
    assert_eq!(world[0].transform_point(Vec3::ZERO), Vec3::ZERO);
    assert_eq!(
        world[1].transform_point(Vec3::ZERO),
        Vec3::new(1.0, 0.0, 0.0)
    );
    assert_eq!(
        world[2].transform_point(Vec3::ZERO),
        Vec3::new(1.0, 1.0, 0.0)
    );
}

/// A `.bor` with no `F` (every parent `None`) composes to the local transforms — the flat model,
/// as a fallback rather than a second code path.
#[test]
fn a_skeleton_without_f_composes_to_the_flat_model() {
    let flat = Skeleton {
        bones: vec![
            bone(0, None, Vec3::ZERO, Quat::IDENTITY),
            bone(1, None, Vec3::new(1.0, 0.0, 0.0), Quat::IDENTITY),
        ],
    };
    let world = flat.world_reference();
    assert_eq!(world[0].transform_point(Vec3::ZERO), Vec3::ZERO);
    assert_eq!(
        world[1].transform_point(Vec3::ZERO),
        Vec3::new(1.0, 0.0, 0.0)
    );
}

/// A child bone moves when its parent rotates, and the flat model (each bone its own delta) does
/// **not** — the difference is exactly the parent motion the flat model cannot express.
#[test]
fn a_child_bone_inherits_its_parents_motion() {
    let skeleton = chain_skeleton();
    // Only `B0` is posed; `B1` and `B2` stay at their reference locals.
    let mut pose = Pose {
        bones: skeleton.reference(),
    };
    // A quarter turn about z: w = cos(45°), z = sin(45°).
    let half = std::f32::consts::FRAC_1_SQRT_2;
    pose.bones[0] = LocalPose {
        position: Vec3::ZERO,
        rotation: Quat::new(half, 0.0, 0.0, half),
    };

    let hierarchical = skeleton.world_pose(&pose);
    // B0 turns about the origin: its own world is the turn.
    assert!((hierarchical[0].transform_point(Vec3::ZERO) - Vec3::ZERO).length() < 1e-5);
    // B1, one unit along +x, is carried to +y.
    let b1 = hierarchical[1].transform_point(Vec3::ZERO);
    assert!(
        (b1 - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-5,
        "B1 should be at +y, got {b1:?}"
    );
    // B2, one more unit along +y from B1, is carried to -x from B1.
    let b2 = hierarchical[2].transform_point(Vec3::ZERO);
    assert!(
        (b2 - Vec3::new(-1.0, 1.0, 0.0)).length() < 1e-5,
        "B2 should be at (-1,1,0), got {b2:?}"
    );

    // The flat model, for contrast: a skeleton with the same locals but no parents.
    let flat = Skeleton {
        bones: vec![
            bone(0, None, Vec3::ZERO, Quat::IDENTITY),
            bone(1, None, Vec3::new(1.0, 0.0, 0.0), Quat::IDENTITY),
            bone(2, None, Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY),
        ],
    };
    let flat_world = flat.world_pose(&pose);
    assert_eq!(
        flat_world[1].transform_point(Vec3::ZERO),
        Vec3::new(1.0, 0.0, 0.0),
        "the flat model leaves B1 where its own local put it"
    );

    // And the *mesh* shows it: a vertex bound to B2 moves under the hierarchy and not flat.
    let bound = vertex_bound_to("bound_to_b2", Vec3::new(1.0, 1.0, 0.0), 2);
    let deformed = bound.deform(&pose, &skeleton);
    let flat_deformed = bound.deform(&pose, &flat);
    assert!(
        (Vec3::from_array(deformed.vertices[0].position) - Vec3::new(-1.0, 1.0, 0.0)).length()
            < 1e-5
    );
    assert_eq!(
        flat_deformed.vertices[0].position, bound.vertices[0].position,
        "under the flat model a vertex on a child bone does not move"
    );
}

/// At the reference pose every bone's delta is the identity, so the deformed mesh is the bind
/// mesh — the check that the composition is self-consistent.
#[test]
fn skinning_at_the_reference_pose_is_the_identity() {
    let skeleton = chain_skeleton();
    let mesh = Mesh {
        name: "triangle".to_string(),
        vertices: vec![
            Vertex {
                position: [0.0, 0.0, 0.0],
                normal: Vec3::Y.to_array(),
                uv: [0.0, 0.0],
            },
            Vertex {
                position: [1.0, 0.0, 0.0],
                normal: Vec3::Y.to_array(),
                uv: [0.0, 0.0],
            },
            Vertex {
                position: [1.0, 1.0, 0.0],
                normal: Vec3::Y.to_array(),
                uv: [0.0, 0.0],
            },
        ],
        indices: vec![0, 1, 2],
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: 3,
            material: 0,
        }],
        skin: Some(vec![
            SkinVertex {
                bone: [0, 0, 0, 0],
                weight: [1.0, 0.0, 0.0, 0.0],
            },
            SkinVertex {
                bone: [1, 0, 0, 0],
                weight: [1.0, 0.0, 0.0, 0.0],
            },
            SkinVertex {
                bone: [2, 0, 0, 0],
                weight: [1.0, 0.0, 0.0, 0.0],
            },
        ]),
    };
    let reference_pose = Pose {
        bones: skeleton.reference(),
    };
    let deformed = mesh.deform(&reference_pose, &skeleton);
    assert!(deformed.skin.is_none(), "a deformed mesh carries no skin");
    for (a, b) in deformed.vertices.iter().zip(mesh.vertices.iter()) {
        for k in 0..3 {
            assert!(
                (a.position[k] - b.position[k]).abs() < 1e-5,
                "reference deformation moved a vertex: {a:?} vs {b:?}"
            );
        }
    }
}

/// A vertex bound to two bones lands **between** them, and a one-bone binding does not — the
/// positive and negative control for the weighted blend.
#[test]
fn a_vertex_bound_to_two_bones_lands_between_them() {
    // Two independent root bones at the origin.
    let skeleton = Skeleton {
        bones: vec![
            bone(0, None, Vec3::ZERO, Quat::IDENTITY),
            bone(1, None, Vec3::ZERO, Quat::IDENTITY),
        ],
    };
    // Bone 0 is translated +4 along x, bone 1 stays at its reference.
    let mut pose = identity_pose(2);
    pose.bones[0] = LocalPose {
        position: Vec3::new(4.0, 0.0, 0.0),
        rotation: Quat::IDENTITY,
    };

    let mut blended = vertex_bound_to("blend", Vec3::ZERO, 0);
    blended.skin = Some(vec![SkinVertex {
        bone: [0, 1, 0, 0],
        weight: [0.5, 0.5, 0.0, 0.0],
    }]);
    let out = blended.deform(&pose, &skeleton);
    let p = Vec3::from_array(out.vertices[0].position);
    assert!(
        (p - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-5,
        "a 50/50 vertex should sit at the midpoint (2,0,0), got {p:?}"
    );

    // Negative control: all the weight on bone 0 lands on bone 0, not between.
    let mut single = vertex_bound_to("single", Vec3::ZERO, 0);
    single.skin = Some(vec![SkinVertex {
        bone: [0, 1, 0, 0],
        weight: [1.0, 0.0, 0.0, 0.0],
    }]);
    let out = single.deform(&pose, &skeleton);
    let p = Vec3::from_array(out.vertices[0].position);
    assert!((p - Vec3::new(4.0, 0.0, 0.0)).length() < 1e-5, "{p:?}");
}

/// A malformed cycle in the parent links must terminate, not loop (`AGENTS.md`, rule "No panics on input").
#[test]
fn a_cyclic_hierarchy_is_bounded_and_never_hangs() {
    let cyclic = Skeleton {
        bones: vec![
            bone(0, Some(1), Vec3::ZERO, Quat::IDENTITY),
            bone(1, Some(0), Vec3::new(1.0, 0.0, 0.0), Quat::IDENTITY),
        ],
    };
    assert!(!cyclic.is_forest(), "a cycle is not a forest");
    let world = cyclic.world_reference();
    assert_eq!(world.len(), 2);
    assert!(world.iter().all(|m| m.is_finite()));
}

// ---------------------------------------------------------------------------
// Corpus measurements
// ---------------------------------------------------------------------------

fn corpus() -> Option<std::path::PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
}

fn files_with(dir: &std::path::Path, ext: &str) -> Vec<std::path::PathBuf> {
    fn go(dir: &std::path::Path, ext: &str, out: &mut Vec<std::path::PathBuf>, depth: usize) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                go(&p, ext, out, depth.saturating_add(1));
            } else if p
                .extension()
                .map(|x| x.eq_ignore_ascii_case(ext))
                .unwrap_or(false)
            {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    go(dir, ext, &mut out, 0);
    out.sort();
    out
}

/// Every sampled `.bor` is a forest: `F` is `-1` or an in-range parent, one parent per bone, no
/// cycle. This is the measurement that makes "compose down the tree" well defined.
#[test]
fn the_bor_hierarchy_is_a_forest_over_a_sample() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let dir = root.join("animation");
    if !dir.is_dir() {
        println!("skip: no animation directory");
        return;
    }
    let sample: Vec<_> = files_with(&dir, "bor").into_iter().take(200).collect();
    assert!(!sample.is_empty(), "the .bor population is empty");
    let mut bones = 0usize;
    let mut roots = 0usize;
    let mut files = 0usize;
    for path in &sample {
        let bor = sf_assets::BorDocument::load(path).unwrap();
        let skeleton = Skeleton::from_bor(&bor);
        if skeleton.bone_count() == 0 {
            continue;
        }
        assert!(
            skeleton.is_forest(),
            "{}: F is not a parent index into the bone list",
            path.display()
        );
        bones += skeleton.bone_count();
        roots += skeleton.bones.iter().filter(|b| b.parent.is_none()).count();
        files += 1;
    }
    assert!(files > 0, "no .bor with bones was sampled");
    println!("bor forest verified on {files} files, {bones} bones, {roots} roots");
}

/// The reference pose is **local**: composing the `.bor` chain of `figure_npc_sleepingdwarf`
/// turns the spine's bone lengths into a spine that climbs the mesh, and the flat (world) reading
/// collapses it. This is the numeric demonstration of locality that `docs/PARITY.md` (E-11, Part B) left
/// open.
#[test]
fn the_composed_reference_skeleton_is_a_spine_not_a_collapsed_cloud() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let bor_path = root.join("animation").join("figure_npc_sleepingdwarf.bor");
    if !bor_path.is_file() {
        println!("skip: the dwarf .bor is absent");
        return;
    }
    let bor = sf_assets::BorDocument::load(&bor_path).unwrap();
    let skeleton = Skeleton::from_bor(&bor);
    let names = skeleton.bone_names();
    let index_of = |name: &str| names.iter().position(|n| n == name);

    // The spine chain, in the file: bip_dwarf -> Pelvis -> Spine -> Spine1 -> Neck -> Head.
    let chain = [
        "bip_dwarf",
        "bip_dwarf Pelvis",
        "bip_dwarf Spine",
        "bip_dwarf Spine1",
        "bip_dwarf Neck",
        "bip_dwarf Head",
    ];
    let world = skeleton.world_reference();
    let mut zs = Vec::new();
    for name in chain {
        let Some(i) = index_of(name) else {
            println!("skip: bone '{name}' not present");
            return;
        };
        zs.push(world[i].transform_point(Vec3::ZERO).z);
    }
    // The composed spine climbs: each segment's world z is at or above the previous (the pelvis
    // and the root share a level), and the whole chain rises by more than half a unit.
    for pair in zs.windows(2) {
        assert!(
            pair[1] >= pair[0] - 1e-6,
            "the composed spine is not non-decreasing: {zs:?}"
        );
    }
    let climb = zs.last().unwrap_or(&0.0) - zs.first().unwrap_or(&0.0);
    assert!(climb > 0.5, "the composed spine only climbs {climb}");

    // The flat reading puts every bone at its own local offset, so the chain does not climb.
    let flat = Skeleton {
        bones: skeleton
            .bones
            .iter()
            .map(|b| SkeletonBone {
                parent: None,
                ..b.clone()
            })
            .collect(),
    };
    let flat_world = flat.world_reference();
    let flat_climb = flat_world[index_of("bip_dwarf Head").unwrap_or(0)]
        .transform_point(Vec3::ZERO)
        .z
        - flat_world[index_of("bip_dwarf").unwrap_or(0)]
            .transform_point(Vec3::ZERO)
            .z;
    assert!(
        flat_climb < 0.1,
        "the flat reading should not climb; got {flat_climb}"
    );
    println!(
        "dwarf spine composed z: {:?} (climb {climb:.3}); flat climb {flat_climb:.3}",
        zs.iter()
            .map(|z| (z * 1000.0).round() / 1000.0)
            .collect::<Vec<_>>()
    );
}

/// A real figure's mesh deforms at a non-reference tick, and the deformation depends on the
/// hierarchy: a vertex bound to a bone that is not the root moves under the composed skeleton.
#[test]
fn a_real_figure_deforms_with_the_hierarchy() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let skin_dir = root.join("skinning").join("b20");
    let stem = "figure_npc_saurian_undead";
    let mesh = skin_dir.join(format!("{stem}.msb"));
    let bsi = skin_dir.join(format!("{stem}.bsi"));
    let bor = root.join("animation").join(format!("{stem}.bor"));
    // The **walk** clip, not the stem-matched rest pose: a figure's `.bob` files are one per
    // animation and most do not share the skeleton's stem (`figure_<x>_walk.bob` on
    // `figure_<x>.bor`), which is why the binding is ordinal rather than by name. The
    // stem-matched clip is a single static pose (both its keys are equal), so it cannot show
    // motion.
    let bob = root.join("animation").join(format!("{stem}_walk.bob"));
    if !(mesh.is_file() && bsi.is_file() && bor.is_file() && bob.is_file()) {
        println!("skip: the figure asset set is incomplete");
        return;
    }
    let msb = sf_assets::MsbDocument::load(&mesh).unwrap();
    let bsi = sf_assets::BsiDocument::load(&bsi).unwrap();
    let bor = sf_assets::BorDocument::load(&bor).unwrap();
    let bob = sf_assets::BobDocument::load(&bob).unwrap();
    let skeleton = Skeleton::from_bor(&bor);
    let binding = sf_render::scene::SkinBinding::from_bsi(&bsi, msb.submesh_count()).unwrap();
    let (bound, gap) = Mesh::from_msb(&msb, stem, Some((&binding, &skeleton)));
    assert!(gap.is_none(), "the figure should bind: {gap:?}");
    assert!(bound.skin.is_some(), "the figure mesh carries skin");

    let animation = sf_render::anim::Animation::from_bob(&bob);
    assert_eq!(animation.track_count(), skeleton.bone_count());

    // Two ticks from the file's own key times, so the poses are guaranteed to differ: the
    // midpoints of the first two intervals of the track with the most rotation keys.
    let tps = 40u32;
    let (_, times) = animation
        .tracks
        .iter()
        .enumerate()
        .max_by_key(|(_, t)| t.rotation_key_count())
        .map(|(i, t)| (i, t.rotation_times.clone()))
        .expect("the animation has tracks");
    assert!(
        times.len() >= 2,
        "the busiest track has {} keys",
        times.len()
    );
    let tick_at = |i: usize| -> u64 {
        let a = times.get(i).copied().unwrap_or(0.0);
        let b = times.get(i + 1).copied().unwrap_or(a);
        ((f64::from(a + b) * 0.5) * f64::from(tps)).round() as u64
    };
    let n = times.len();
    let tick_a = 0u64;
    let tick_b = tick_at(n / 3);
    let tick_c = tick_at(2 * n / 3);
    assert!(
        tick_a < tick_b && tick_b < tick_c,
        "ticks {tick_a}/{tick_b}/{tick_c}"
    );

    let pose_a = animation.pose_at_tick(tick_a, tps);
    let pose_b = animation.pose_at_tick(tick_b, tps);
    let pose_c = animation.pose_at_tick(tick_c, tps);
    let a = bound.deform(&pose_a, &skeleton);
    let b = bound.deform(&pose_b, &skeleton);
    let c = bound.deform(&pose_c, &skeleton);
    let max_delta = |x: &Mesh, y: &Mesh| {
        x.vertices
            .iter()
            .zip(y.vertices.iter())
            .map(|(p, q)| (Vec3::from_array(p.position) - Vec3::from_array(q.position)).length())
            .fold(0.0f32, f32::max)
    };
    let moved = |x: &Mesh, y: &Mesh| {
        x.vertices
            .iter()
            .zip(y.vertices.iter())
            .filter(|(p, q)| {
                (Vec3::from_array(p.position) - Vec3::from_array(q.position)).length() > 1e-4
            })
            .count()
    };
    let weighted = bound
        .skin
        .as_ref()
        .map(|s| s.iter().filter(|v| v.total_weight() > 1e-6).count())
        .unwrap_or(0);
    println!(
        "{stem}: duration {:.3}s, ticks {tick_a}/{tick_b}/{tick_c}; weighted vertices {weighted}/{}; \
         moved {}/{} (a->b), {}/{} (a->c); max move {:.4}",
        animation.duration,
        bound.vertices.len(),
        moved(&a, &b),
        bound.vertices.len(),
        moved(&a, &c),
        bound.vertices.len(),
        max_delta(&a, &b)
    );
    assert!(
        moved(&a, &b) > 0,
        "ticks {tick_a} and {tick_b} produced the same mesh"
    );
    assert!(
        moved(&a, &c) > 0,
        "ticks {tick_a} and {tick_c} produced the same mesh"
    );

    // Negative control: at the reference pose the mesh is the bind pose.
    let reference = Pose {
        bones: skeleton.reference(),
    };
    let rest = bound.deform(&reference, &skeleton);
    let max_move = rest
        .vertices
        .iter()
        .zip(bound.vertices.iter())
        .map(|(x, y)| (Vec3::from_array(x.position) - Vec3::from_array(y.position)).length())
        .fold(0.0f32, f32::max);
    assert!(
        max_move < 1e-4,
        "the reference pose moved a vertex by {max_move}"
    );
    println!(
        "figure {stem}: ticks {tick_a}/{tick_b}/{tick_c} differ on {} / {} vertices",
        moved(&a, &b),
        moved(&b, &c)
    );
}

/// A synthetic skeleton from a `.bor` text, to show `F` is read as a parent index end to end.
#[test]
fn f_is_read_as_a_parent_index_from_the_text() {
    let bor = sf_assets::BorDocument::parse(
        b"[AnimData]\n{\n\tNOB = 3\n\tNOSV = 0\n\t[B0]\n\t{\n\t\tN = \"root\"\n\t\tId = 0\n\t\tF = -1\n\t\t[SV0]\n\t\t{\n\t\t\tT = 0.000000\n\t\t\tP = 0.000000, 0.000000, 0.000000\n\t\t\tRre = 1.000000\n\t\t\tRim = 0.000000, 0.000000, 0.000000\n\t\t}\n\t}\n\t[B1]\n\t{\n\t\tN = \"mid\"\n\t\tId = 1\n\t\tF = 0\n\t\t[SV0]\n\t\t{\n\t\t\tT = 0.000000\n\t\t\tP = 1.000000, 0.000000, 0.000000\n\t\t\tRre = 1.000000\n\t\t\tRim = 0.000000, 0.000000, 0.000000\n\t\t}\n\t}\n\t[B2]\n\t{\n\t\tN = \"tip\"\n\t\tId = 2\n\t\tF = 1\n\t\t[SV0]\n\t\t{\n\t\t\tT = 0.000000\n\t\t\tP = 0.000000, 1.000000, 0.000000\n\t\t\tRre = 1.000000\n\t\t\tRim = 0.000000, 0.000000, 0.000000\n\t\t}\n\t}\n}\n",
    )
    .unwrap();
    let skeleton = Skeleton::from_bor(&bor);
    assert_eq!(skeleton.parents(), vec![None, Some(0), Some(1)]);
    let world = skeleton.world_reference();
    assert_eq!(
        world[2].transform_point(Vec3::ZERO),
        Vec3::new(1.0, 1.0, 0.0)
    );
}
