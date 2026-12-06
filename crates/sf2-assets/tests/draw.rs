// SPDX-License-Identifier: GPL-3.0-or-later
//! The draw-ready form over the retail corpus (`docs/spec/SF2-ASSETS.md`, SF2-ASSETS-DRAW,
//! -WINDING, -FORWARD, -SELECT, -CROSSFADE). Needs `SPELLFORCE2_INSTALL` (the Gold PAKs); the
//! `.ams` selection also runs over the Faith in Destiny loose files when `SPELLFORCE2_FID_INSTALL`
//! is set.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{fid_install, files_with, install, mount};
use sf2_assets::ams::{pick_variant, AnimSet, Select};
use sf2_assets::crossfade::Crossfade;
use sf2_assets::draw::{face_vector, ModelData, NormalSource, UvSource};
use sf2_assets::drs::Drs;
use sf2_assets::figure::Figure;
use sf2_assets::ska::{blend, Clip};
use sf2_assets::srrd::Srrd;
use sf2_assets::visjob;

/// Every skinned figure of the mount, by name.
fn figures(mount: &sf2_pak::Mount) -> Vec<(String, Figure)> {
    let mut names: Vec<String> = mount
        .keys()
        .into_iter()
        .filter(|k| k.to_ascii_lowercase().ends_with(".drs"))
        .map(str::to_string)
        .collect();
    names.sort();
    let mut out = Vec::new();
    for name in names {
        let bytes = mount.read(&name).unwrap();
        let figure = if Srrd::is_srrd(&bytes) {
            Figure::from_srrd(&Srrd::parse(&bytes).unwrap())
        } else {
            Figure::from_drs(&Drs::parse(&bytes).unwrap())
        };
        if let Some(figure) = figure {
            out.push((name, figure));
        }
    }
    out
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `(signed volume, triangles whose face vector agrees with the stored normals, triangles judged)`.
fn winding(model: &ModelData) -> (f64, usize, usize) {
    let mut volume = 0.0f64;
    let (mut agree, mut judged) = (0, 0);
    for submesh in &model.submeshes {
        let range =
            submesh.first_index as usize..(submesh.first_index + submesh.index_count) as usize;
        for triangle in model.indices[range].as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(|i| model.positions[i as usize]);
            let face = face_vector(a, b, c);
            volume += f64::from(dot(a, face_vector([0.0; 3], b, c))) / 6.0;
            if submesh.normals == NormalSource::Stored {
                let mean = triangle.iter().fold([0.0; 3], |sum, i| {
                    let n = model.normals[*i as usize];
                    [sum[0] + n[0], sum[1] + n[1], sum[2] + n[2]]
                });
                let along = dot(face, mean);
                if along != 0.0 {
                    judged += 1;
                    agree += usize::from(along > 0.0);
                }
            }
        }
    }
    (volume, agree, judged)
}

#[test]
fn every_figure_yields_a_model() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: draw test skipped");
        return;
    };
    let mount = mount(&install);
    let keys: BTreeSet<String> = mount
        .keys()
        .into_iter()
        .map(|k| k.to_ascii_lowercase())
        .collect();
    let all = figures(&mount);

    let mut vertices = 0usize;
    let mut computed = BTreeMap::<u32, usize>::new();
    let mut uv_unknown = BTreeMap::<u32, usize>::new();
    let mut unskinned = 0usize;
    let mut dropped = 0usize;
    let mut missing_textures = BTreeSet::new();
    let mut listed_normals = 0usize;
    let mut nor_beside = 0usize;
    let mut classes = BTreeMap::<u16, usize>::new();
    let (mut positive, mut negative, mut large_negative) = (0usize, 0usize, 0usize);
    let (mut agree, mut judged) = (0usize, 0usize);
    let mut volume_outliers = Vec::new();
    let mut normal_outliers = Vec::new();

    for (name, figure) in &all {
        let model = ModelData::from_figure(name, figure);
        let n = model.positions.len();
        assert_eq!((model.normals.len(), model.uvs.len()), (n, n), "{name}");
        assert_eq!(model.skin.as_ref().map(Vec::len), Some(n), "{name}");
        assert_eq!(
            model.submeshes.len(),
            figure.mesh_file.meshes.len(),
            "{name}"
        );
        assert_eq!(model.materials.len(), model.submeshes.len(), "{name}");
        assert!(n > 0 && !model.indices.is_empty(), "{name}");
        assert!(model.indices.iter().all(|i| (*i as usize) < n), "{name}");
        assert!(
            model.positions.iter().flatten().all(|v| v.is_finite()),
            "{name}"
        );
        for normal in &model.normals {
            assert!(
                (dot(*normal, *normal) - 1.0).abs() < 1e-3,
                "{name} {normal:?}"
            );
        }
        assert!(model.uvs.iter().flatten().all(|v| v.is_finite()), "{name}");
        vertices += n;
        dropped += model.dropped_triangles;
        unskinned += model.unskinned_vertices;
        for submesh in &model.submeshes {
            if submesh.normals == NormalSource::Computed {
                *computed.entry(submesh.revision).or_default() += 1;
            }
            if submesh.uvs == UvSource::Unknown {
                *uv_unknown.entry(submesh.revision).or_default() += 1;
            }
        }
        let folder = name.to_ascii_lowercase();
        let folder = folder.rsplit_once('\\').map_or("", |(dir, _)| dir);
        let exists = |stem: &str| {
            ["dds", "tga"]
                .iter()
                .any(|e| keys.contains(&format!("{folder}\\{}.{e}", stem.to_ascii_lowercase())))
        };
        for material in &model.materials {
            *classes.entry(material.class).or_default() += 1;
            listed_normals += usize::from(material.normal.is_some());
            for stem in [&material.colour, &material.specular, &material.normal]
                .into_iter()
                .flatten()
            {
                if !exists(stem) {
                    missing_textures.insert(format!("{folder}\\{stem}"));
                }
            }
            if let Some(colour) = &material.colour {
                if let Some((base, _)) = colour.to_ascii_lowercase().rsplit_once("_col") {
                    nor_beside += usize::from(exists(&format!("{base}_nor")));
                }
            }
        }

        let (volume, a, j) = winding(&model);
        if volume > 0.0 {
            positive += 1;
        } else {
            negative += 1;
            large_negative += usize::from(volume < -0.01);
            volume_outliers.push(format!("{name} ({volume:.4})"));
        }
        agree += a;
        judged += j;
        if j > 0 && a * 2 < j {
            normal_outliers.push(format!("{name} ({a}/{j})"));
        }
    }

    println!("figures {}, vertices {vertices}", all.len());
    println!("computed-normal meshes by revision {computed:x?}");
    println!("unknown-uv meshes by revision {uv_unknown:x?}");
    println!("unskinned vertices {unskinned}, dropped triangles {dropped}");
    println!("material classes {classes:x?}");
    println!(
        "listed _nor textures {listed_normals}, colour maps with a _nor file beside {nor_beside}"
    );
    println!(
        "missing textures {}: {:?}",
        missing_textures.len(),
        missing_textures
    );
    println!("signed volume: positive {positive}, negative {negative}");
    println!("  negative: {volume_outliers:#?}");
    println!("triangles along the stored normals: {agree} of {judged}");
    println!("  figures mostly against: {normal_outliers:#?}");

    assert_eq!(all.len(), 709);
    assert_eq!(dropped, 0);
    assert_eq!(unskinned, 0);
    // The volume of a flat or open mesh (a hair card, a roof add-on) has no sign worth reading: the
    // 16 figures that come out negative all enclose less than 0.01.
    assert_eq!(large_negative, 0, "volume sign");
    assert!(agree * 100 >= judged * 99, "winding against the normals");
}

/// The sum, per skeleton, of the vectors from an ankle bone to the ball of the same foot.
#[test]
fn bipeds_face_one_way() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: draw test skipped");
        return;
    };
    let mount = mount(&install);
    let all = figures(&mount);
    if let Some((name, guard)) = all
        .iter()
        .find(|(n, _)| n.ends_with("figure_human_guard.drs"))
    {
        let bones: Vec<_> = (0..guard.skeleton.len())
            .filter_map(|p| guard.skeleton.name_of_pose(p))
            .collect();
        println!("{name}: {bones:?}");
    }
    let (mut forward, mut backward) = (0usize, 0usize);
    let mut against = Vec::new();
    let mut without = 0usize;
    let (mut right_at_minus_x, mut right_at_plus_x) = (0usize, 0usize);
    let (mut least, mut ratio) = (f32::MAX, f32::MAX);
    for (name, figure) in &all {
        let skeleton = &figure.skeleton;
        let at = |pose: usize| {
            let m = skeleton.bind_world(pose).unwrap();
            [m[0][3], m[1][3], m[2][3]]
        };
        let mut sum = [0.0f32; 3];
        let mut pairs = 0;
        for ball in 0..skeleton.len() {
            let Some(label) = skeleton.name_of_pose(ball) else {
                continue;
            };
            let label = label.to_ascii_lowercase();
            let Some(side) = ["_r_", "_l_"].into_iter().find(|s| label.contains(s)) else {
                continue;
            };
            if !label.contains("ball") {
                continue;
            }
            // The nearest ancestor named an ankle on the same side.
            let mut parent = skeleton.parent_of_pose(ball);
            while let Some(p) = parent {
                if skeleton.name_of_pose(p).is_some_and(|n| {
                    let n = n.to_ascii_lowercase();
                    n.contains("ankle") && n.contains(side)
                }) {
                    let d = sub(at(ball), at(p));
                    sum = [sum[0] + d[0], sum[1] + d[1], sum[2] + d[2]];
                    pairs += 1;
                    break;
                }
                parent = skeleton.parent_of_pose(p);
            }
        }
        let palm = |side: &str| {
            (0..skeleton.len()).find(|p| {
                skeleton.name_of_pose(*p).is_some_and(|n| {
                    n.to_ascii_lowercase()
                        .starts_with(&format!("fig_palm_{side}_"))
                })
            })
        };
        if let (Some(r), Some(l)) = (palm("r"), palm("l")) {
            if at(r)[0] < at(l)[0] {
                right_at_minus_x += 1;
            } else {
                right_at_plus_x += 1;
            }
        }
        if pairs == 0 {
            without += 1;
            continue;
        }
        least = least.min(sum[2].abs());
        ratio = ratio.min(sum[2].abs() / sum[0].abs().max(1e-6));
        if sum[2] > 0.0 {
            forward += 1;
            against.push(format!("{name} {sum:?}"));
        } else {
            backward += 1;
        }
    }
    println!(
        "ball ahead of ankle along +z: {forward}, along -z: {backward}, no such pair {without}"
    );
    println!("smallest |z| sum {least}, smallest |z|/|x| {ratio}");
    println!("{against:#?}");
    println!("right palm at -x: {right_at_minus_x}, at +x: {right_at_plus_x}");
    assert!(forward + backward > 100);
    assert!(backward * 100 >= (forward + backward) * 98, "forward is -z");
    assert!(right_at_minus_x * 100 >= (right_at_minus_x + right_at_plus_x) * 98);
}

/// The Gold sets, and the loose Faith in Destiny sets when that install is named.
fn sets() -> Option<Vec<(String, AnimSet)>> {
    let install = install()?;
    let mount = mount(&install);
    let mut names: Vec<String> = mount
        .keys()
        .into_iter()
        .filter(|k| k.to_ascii_lowercase().ends_with(".ams"))
        .map(str::to_string)
        .collect();
    names.sort();
    let mut out: Vec<(String, AnimSet)> = names
        .into_iter()
        .map(|n| {
            let set = AnimSet::parse(&mount.read(&n).unwrap());
            (n, set)
        })
        .collect();
    if let Some(fid) = fid_install() {
        for (path, name) in files_with(&fid, "ams") {
            let set = AnimSet::parse(&std::fs::read(path).unwrap());
            out.push((format!("fid:{name}"), set));
        }
    }
    Some(out)
}

#[test]
fn every_set_entry_can_be_selected() {
    let Some(sets) = sets() else {
        println!("SPELLFORCE2_INSTALL is not set: draw test skipped");
        return;
    };
    let mut entries = 0usize;
    let mut shadowed = Vec::new();
    let mut mixed = 0usize;
    let mut attitudes = BTreeMap::<u32, usize>::new();
    let mut jobs = BTreeMap::<u32, usize>::new();
    for (name, set) in &sets {
        for entry in &set.animations {
            entries += 1;
            *jobs.entry(entry.job).or_default() += 1;
            if let Some(a) = entry.attitude {
                *attitudes.entry(a).or_default() += 1;
            }
            let weighted = entry.variants.iter().filter(|v| v.weight.is_some()).count();
            mixed += usize::from(weighted != 0 && weighted != entry.variants.len());
            if entry.variants.is_empty() {
                shadowed.push(format!("{name}: job {} has no variant", entry.job));
                continue;
            }
            let sel = Select {
                job: entry.job,
                weapon: entry.weapon,
                at_war: entry.attitude == Some(1),
                speed: entry.distance_value,
                spell: entry.spell,
            };
            let chosen = set
                .select(&sel)
                .unwrap_or_else(|| panic!("{name}: {sel:?} selects nothing"));
            let picked = pick_variant(chosen.variants, entries as u64);
            assert!(picked < chosen.variants.len(), "{name}");
            if chosen.animation != entry {
                shadowed.push(format!("{name}: job {} {sel:?}", entry.job));
            }
        }
    }
    let at_war_without_idle: Vec<&str> = sets
        .iter()
        .filter(|(_, set)| {
            let idles = set.animations.iter().filter(|a| a.job == visjob::IDLE);
            idles.clone().next().is_some()
                && !idles
                    .clone()
                    .any(|a| a.attitude != Some(0) && !a.variants.is_empty())
        })
        .map(|(name, _)| name.as_str())
        .collect();
    println!("sets whose every idle is attitude 0: {at_war_without_idle:?}");
    println!("sets {}, entries {entries}", sets.len());
    println!("entries by job {jobs:?}");
    println!("attitude values {attitudes:?}, entries mixing weighted and unweighted {mixed}");
    println!(
        "entries another (earlier, equally fitting) entry answers for: {}",
        shadowed.len()
    );
    for line in shadowed.iter().take(40) {
        println!("  {line}");
    }
    assert!(jobs.keys().all(|j| visjob::name(*j).is_some()), "{jobs:?}");
}

#[test]
fn the_crossfade_table_reads() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: draw test skipped");
        return;
    };
    let mount = mount(&install);
    let bytes = mount
        .read("base\\data\\crossfadedurationtable.xml")
        .unwrap();
    let table = Crossfade::parse(&bytes);
    println!("pairs {}, unknown {:?}", table.len(), table.unknown_names);
    for ((a, b), d) in table.pairs() {
        println!("  {a} {b} {d}");
    }
    // The first element lists Idle itself with 0.1; the later 0.0 element does not replace it.
    assert_eq!(table.duration(visjob::IDLE, visjob::IDLE), Some(0.1));
    assert_eq!(table.duration(visjob::WALK, visjob::IDLE), Some(0.1));
    assert_eq!(table.duration(visjob::IDLE, visjob::HIT), Some(0.1));
    assert_eq!(table.duration(25, 24), Some(2.0));
    assert_eq!(table.duration(visjob::WALK, visjob::RUN), None);
    assert_eq!(
        table.unknown_names,
        [
            "kVisJobChop",
            "kVisJobCollectIron",
            "kVisJobCollectMithril",
            "VisJobWalk"
        ]
    );
}

/// Every clip the figure's own set names, sampled at five times, looping, plus a half blend with the
/// first: no non-finite number, and the binding agrees with the per-bone search.
#[test]
fn sampled_poses_are_finite() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: draw test skipped");
        return;
    };
    let mount = mount(&install);
    let key = |path: &str| {
        path.replace('/', "\\")
            .trim_start_matches(".\\")
            .to_string()
    };
    let mut clips = BTreeMap::<String, Option<Clip>>::new();
    let mut absent_paths = BTreeSet::new();
    let (mut with_set, mut sampled, mut absent, mut unbound, mut checked) = (0, 0, 0, 0, 0);
    let mut worst = 0.0f32;
    for (name, figure) in &figures(&mount) {
        let model = name.rsplit_once('.').map_or(name.as_str(), |(m, _)| m);
        let Ok(bytes) = mount.read(&format!("{model}.ams")) else {
            continue;
        };
        with_set += 1;
        let set = AnimSet::parse(&bytes);
        let paths: BTreeSet<String> = set
            .animations
            .iter()
            .flat_map(|a| a.variants.iter().map(|v| key(&v.path)))
            .collect();
        let mut first = None;
        for path in paths {
            let clip = clips
                .entry(path.clone())
                .or_insert_with(|| mount.read(&path).ok().map(|b| Clip::read(&b).unwrap()));
            let Some(clip) = clip else {
                absent += 1;
                absent_paths.insert(path.clone());
                continue;
            };
            let binding = clip.bind(&figure.skeleton);
            unbound += binding.unbound_tracks;
            for step in 0..=4 {
                let t = step as f32 / 4.0;
                let locals = figure.local_pose(clip, &binding, t, true);
                let reference = first.get_or_insert_with(|| locals.clone());
                let mixed = blend(reference, &locals, 0.5);
                for set in [&locals, &mixed] {
                    let pose = figure.world_from_locals(set);
                    assert!(
                        pose.bones.iter().flatten().flatten().all(|v| v.is_finite()),
                        "{name} {path} {t}"
                    );
                }
                if checked < 200 {
                    checked += 1;
                    for (index, local) in locals.iter().enumerate() {
                        let found = clip.sample_bone(figure.pose_hash(index), t, true);
                        if let Some(p) = found.position {
                            worst = worst.max(dot(sub(p, local.pos), sub(p, local.pos)));
                        }
                        if let Some(r) = found.rotation {
                            for (a, b) in r.iter().zip(local.rot) {
                                worst = worst.max((a - b).abs());
                            }
                        }
                    }
                }
                sampled += 1;
            }
        }
    }
    println!(
        "figures with a set {with_set}, poses sampled {sampled}, set paths absent {absent}, unbound tracks {unbound}"
    );
    println!("absent: {absent_paths:#?}");
    assert!(with_set > 0 && sampled > 0);
    assert_eq!(absent, 0, "a set names a clip that is not there");
    assert_eq!(worst, 0.0, "binding against the per-bone search");
}

/// Probes over every material tail and the two unnamed vertex layouts: which flag bits go with a
/// colour map that has holes, whether any `_nor` texture exists, and what the bytes after the
/// position look like.
#[test]
fn material_and_stream_census() {
    use sf2_assets::drs::Payload;
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: draw census skipped");
        return;
    };
    let mount = mount(&install);
    let keys: BTreeSet<String> = mount
        .keys()
        .into_iter()
        .map(|k| k.to_ascii_lowercase())
        .collect();
    let nor: Vec<&String> = keys.iter().filter(|k| k.contains("_nor.")).collect();
    println!(
        "files named *_nor.*: {} e.g. {:?}",
        nor.len(),
        nor.iter().take(5).collect::<Vec<_>>()
    );

    // stem -> Some(has a texel under 128 alpha)
    let mut holes = BTreeMap::<String, Option<bool>>::new();
    // flags -> (with holes, without, unreadable)
    let mut by_flags = BTreeMap::<u32, [usize; 3]>::new();
    // revision -> (vertices, unit vector at 12, finite uv-like pair at 24, streams of the mesh)
    let mut unnamed = BTreeMap::<(u32, u32), (usize, usize, usize, BTreeSet<Vec<u32>>)>::new();
    let mut nor_listed = 0usize;
    let names: Vec<String> = keys
        .iter()
        .filter(|k| k.ends_with(".drs"))
        .cloned()
        .collect();
    for name in &names {
        let bytes = mount.read(name).unwrap();
        let meshes = if Srrd::is_srrd(&bytes) {
            Srrd::parse(&bytes)
                .unwrap()
                .chunks()
                .iter()
                .filter_map(|c| match &c.payload {
                    sf2_assets::srrd::ChunkPayload::MeshFile(m) => Some(m.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        } else {
            Drs::parse(&bytes)
                .unwrap()
                .nodes()
                .iter()
                .filter_map(|n| match &n.payload {
                    Payload::MeshFile(m) => Some(m.clone()),
                    _ => None,
                })
                .collect()
        };
        let folder = name.rsplit_once('\\').map_or("", |(d, _)| d);
        for mesh in meshes.iter().flat_map(|m| &m.meshes) {
            nor_listed += usize::from(mesh.material.normal_map().is_some());
            if let Some(texture) = mesh.material.colour_map() {
                let stem = format!("{folder}\\{}", texture.name.to_ascii_lowercase());
                let state = *holes.entry(stem.clone()).or_insert_with(|| {
                    let bytes = mount.read(&format!("{stem}.dds")).ok()?;
                    let image = sf_image::dds::decode_dds(&bytes).ok()?;
                    Some(image.pixels.as_chunks::<4>().0.iter().any(|p| p[3] < 128))
                });
                let slot = match state {
                    Some(true) => 0,
                    Some(false) => 1,
                    None => 2,
                };
                by_flags.entry(mesh.material.flags).or_default()[slot] += 1;
            }
            let Some(stream) = mesh.position_stream() else {
                continue;
            };
            if !matches!(stream.revision, 0x0000_0001 | 0x0000_0801 | 0x2800_C001) {
                continue;
            }
            let entry = unnamed.entry((stream.revision, stream.stride)).or_default();
            entry
                .3
                .insert(mesh.streams.iter().map(|s| s.revision).collect());
            let float = |at: usize| {
                stream
                    .data
                    .get(at..at + 4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            };
            for vertex in 0..mesh.vertex_count as usize {
                let base = vertex * stream.stride as usize;
                entry.0 += 1;
                if let (Some(x), Some(y), Some(z)) =
                    (float(base + 12), float(base + 16), float(base + 20))
                {
                    entry.1 += usize::from(((x * x + y * y + z * z) - 1.0).abs() < 0.02);
                }
                if stream.stride >= 32 {
                    if let (Some(u), Some(v)) = (float(base + 24), float(base + 28)) {
                        entry.2 += usize::from(u.abs() <= 8.0 && v.abs() <= 8.0);
                    }
                }
            }
        }
    }
    println!("materials listing a _nor texture: {nor_listed}");
    println!("colour maps: {}", holes.len());
    println!("flags -> [colour map with holes, without, unreadable]");
    for (flags, counts) in &by_flags {
        println!("  {flags:08x} {counts:?}");
    }
    for bit in 0..32 {
        let mut set = [0usize; 3];
        let mut clear = [0usize; 3];
        for (flags, counts) in &by_flags {
            let into = if flags & (1 << bit) != 0 {
                &mut set
            } else {
                &mut clear
            };
            for (slot, value) in into.iter_mut().zip(counts) {
                *slot += value;
            }
        }
        if set.iter().sum::<usize>() > 0 {
            println!("  bit {bit:2}: set {set:?} clear {clear:?}");
        }
    }
    for ((revision, stride), (vertices, units, uvs, streams)) in &unnamed {
        println!("revision {revision:08x} stride {stride}: vertices {vertices}, unit at 12 {units}, uv-like at 24 {uvs}, stream sets {streams:x?}");
    }
}
