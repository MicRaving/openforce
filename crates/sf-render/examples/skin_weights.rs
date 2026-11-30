// SPDX-License-Identifier: GPL-3.0-or-later
//! The skin-weight sums of a figure mesh: per submesh, a histogram of the four stored weight
//! bytes' sum and how many vertices name a repeated bone. `skin_weights name...` with
//! `SPELLFORCE_INSTALL` set. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::MsbDocument;
use sf_render::Art;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    // SCAN=1: every `.bor` in the corpus that has the hero rig's 80 bones, with how far its cloth
    // bones (`Bone01`..`Bone10`) rest from the hero's (rotation, degrees; position, metres).
    if std::env::var_os("SCAN").is_some() {
        let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
        let load = |stem: &str| {
            sf_render::scene::Skeleton::from_bor(
                &sf_assets::BorDocument::parse(
                    &std::fs::read(corpus.join(format!("animation/{stem}.bor"))).unwrap(),
                )
                .unwrap(),
            )
        };
        let hero = load("figure_hero_male_chest_naked");
        let mut names: Vec<String> = std::fs::read_dir(corpus.join("animation"))
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter_map(|n| n.strip_suffix(".bor").map(str::to_string))
            .collect();
        names.sort();
        for stem in names {
            let Some(bytes) = std::fs::read(corpus.join(format!("animation/{stem}.bor"))).ok()
            else {
                continue;
            };
            let Ok(doc) = sf_assets::BorDocument::parse(&bytes) else {
                continue;
            };
            let sk = sf_render::scene::Skeleton::from_bor(&doc);
            if sk.bones.len() != hero.bones.len()
                || sk.bones.iter().zip(&hero.bones).any(|(a, b)| {
                    a.name != b.name && !a.name.starts_with("Bip_hero")
                        || (a.name.starts_with("Bip_hero") && a.name != b.name)
                })
            {
                // Same names bone for bone except the last (the mesh-specific root).
                if sk.bones.len() != hero.bones.len()
                    || sk.bones[..79]
                        .iter()
                        .zip(&hero.bones[..79])
                        .any(|(a, b)| a.name != b.name)
                {
                    continue;
                }
            }
            let (mut rot, mut pos) = (0.0f32, 0.0f32);
            for i in 59..69 {
                let (a, b) = (&sk.bones[i], &hero.bones[i]);
                let d = (a.reference_rotation.w * b.reference_rotation.w
                    + a.reference_rotation.x * b.reference_rotation.x
                    + a.reference_rotation.y * b.reference_rotation.y
                    + a.reference_rotation.z * b.reference_rotation.z)
                    .abs()
                    .min(1.0);
                rot = rot.max(2.0 * d.acos().to_degrees());
                pos = pos.max((a.reference_position - b.reference_position).length());
            }
            println!("{stem:<48} cloth rest differs from the hero's: {rot:6.2} deg, {pos:.4} m");
        }
        return;
    }
    if let Ok(clip) = std::env::var("CLIP_STEM") {
        let bob =
            sf_assets::BobDocument::parse(&art.read(&format!("animation/{clip}.bob")).unwrap())
                .unwrap();
        println!("clip {clip}: {} tracks", bob.track_count());
        let skels: Vec<_> = std::env::args()
            .skip(1)
            .map(|name| {
                sf_render::scene::Skeleton::from_bor(
                    &sf_assets::BorDocument::parse(
                        &art.read(&format!("animation/{name}.bor")).unwrap(),
                    )
                    .unwrap(),
                )
            })
            .collect();
        if skels.len() == 2 && std::env::var_os("REFDIFF").is_some() {
            let anim = sf_render::anim::Animation::from_bob(&bob);
            let pose = anim.pose_at(0.0);
            for i in 0..skels[0].bones.len().min(skels[1].bones.len()) {
                let (a, b) = (&skels[0].bones[i], &skels[1].bones[i]);
                let dp = (a.reference_position - b.reference_position).length();
                let c = pose.get(i).unwrap();
                let dc = (a.reference_position - c.position).length();
                let dh = (b.reference_position - c.position).length();
                let ang = |p: sf_render::math::Quat, q: sf_render::math::Quat| {
                    let d = (p.w * q.w + p.x * q.x + p.y * q.y + p.z * q.z)
                        .abs()
                        .min(1.0);
                    2.0 * d.acos().to_degrees()
                };
                let (ra, rb, rc) = (
                    ang(a.reference_rotation, b.reference_rotation),
                    ang(a.reference_rotation, c.rotation),
                    ang(b.reference_rotation, c.rotation),
                );
                if ra > 0.5 || rb > 8.0 {
                    println!(
                        "   rot {i:2} {:<18} rohenRef-heroRef {ra:6.2} deg  rohenRef-clip0 {rb:6.2}  heroRef-clip0 {rc:6.2}",
                        a.name
                    );
                }
                if false {
                    println!(
                    "{i:2} {:<22} |rohenRef-heroRef| {dp:.4}  |rohenRef-clip0| {dc:.4}  |heroRef-clip0| {dh:.4}",
                    a.name
                );
                }
            }
            return;
        }
        for name in std::env::args().skip(1) {
            let sk = sf_render::scene::Skeleton::from_bor(
                &sf_assets::BorDocument::parse(
                    &art.read(&format!("animation/{name}.bor")).unwrap(),
                )
                .unwrap(),
            );
            println!("{name}: {} bones", sk.bones.len());
            let names: Vec<_> = sk.bones.iter().map(|b| b.name.clone()).collect();
            println!("  {names:?}");
        }
        return;
    }
    for name in std::env::args().skip(1) {
        let path = if art.exists(&format!("skinning/b20/{name}.msb")) {
            format!("skinning/b20/{name}.msb")
        } else {
            format!("mesh/{name}.msb")
        };
        let doc = MsbDocument::parse(&art.read(&path).unwrap()).unwrap();
        println!("{name} ({path})");
        if let Some(bor) = art
            .read(&format!("animation/{name}.bor"))
            .and_then(|b| sf_assets::BorDocument::parse(&b).ok())
        {
            let sk = sf_render::scene::Skeleton::from_bor(&bor);
            let odd: Vec<_> = sk
                .bones
                .iter()
                .filter(|b| b.id != Some(b.index as u32))
                .map(|b| (b.index, b.id, b.name.clone()))
                .collect();
            println!(
                "  skeleton: {} bones, ids ordinal: {}, off: {:?}",
                sk.bones.len(),
                sk.ids_are_ordinal(),
                &odd[..odd.len().min(10)]
            );
        }
        for (s, sm) in doc.submeshes.iter().enumerate() {
            let raw = &sm.material_raw;
            println!(
                "  [{s}] material mode {} op {} flags {:#04x} bias {} tex {:?}",
                raw.get(0x0A).copied().unwrap_or(0),
                raw.get(0x0B).copied().unwrap_or(0),
                raw.get(0x0C).copied().unwrap_or(0),
                raw.get(0x0D).copied().unwrap_or(0),
                sm.material_texture_name()
            );
            // BLENDED=1: the vertices that blend two or more bones (index and weight bytes as
            // stored), the ones whose pairing of weight to index matters.
            if std::env::var_os("BLENDED").is_some() {
                for v in sm
                    .vertices
                    .iter()
                    .filter(|v| v.weights.iter().filter(|w| **w > 0).count() > 1)
                    .take(12)
                {
                    println!("      bones {:?} weights {:?}", v.bone_indices, v.weights);
                }
            }
            if std::env::var_os("SAMPLES").is_some() {
                for v in sm
                    .vertices
                    .iter()
                    .step_by((sm.vertices.len() / 6).max(1))
                    .take(6)
                {
                    println!("      bones {:?} weights {:?}", v.bone_indices, v.weights);
                }
            }
            let mut sums: BTreeMap<u32, usize> = BTreeMap::new();
            let mut repeated = 0usize;
            let mut zero_weight_bone = 0usize;
            for v in &sm.vertices {
                let sum: u32 = v.weights.iter().map(|w| u32::from(*w)).sum();
                *sums.entry(sum).or_default() += 1;
                let mut b = v.bone_indices;
                b.sort_unstable();
                if b.windows(2).any(|w| w[0] == w[1]) {
                    repeated += 1;
                }
                if v.weights.contains(&0) {
                    zero_weight_bone += 1;
                }
            }
            let top: Vec<_> = sums.iter().collect();
            println!(
                "  [{s}] {} verts, {repeated} repeat a bone index, {zero_weight_bone} with a zero weight; sums {:?}",
                sm.vertices.len(),
                &top[..top.len().min(12)]
            );
        }
    }
}
