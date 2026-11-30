// SPDX-License-Identifier: GPL-3.0-or-later
//! Which figure meshes carry cloth: per skinned mesh in the install, the vertices (and submeshes)
//! whose skin weight is mostly on the rig's free bones (`Bone01..`, cape, skirt, hair, robe).
//! `cloth_census` with `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS`; `NAMES=1` lists the bone
//! names of the first rig. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use sf_render::scene::{Mesh, Skeleton, SkinBinding};
use std::path::PathBuf;

fn is_cloth_bone(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let n = n.trim_start_matches("bip01 ");
    n.starts_with("bone")
        || n.contains("cape")
        || n.contains("cloak")
        || n.contains("skirt")
        || n.contains("robe")
        || n.contains("hair")
        || n.contains("flag")
        || n.contains("banner")
        || n.contains("cloth")
        || n.contains("tail")
        || n.contains("coat")
}

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
    let mut stems: Vec<String> = std::fs::read_dir(corpus.join("skinning/b20"))
        .map(|d| {
            d.filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter_map(|n| n.strip_suffix(".msb").map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    stems.sort();
    let _ = &install;
    let mut shown_names = false;
    let mut total = 0;
    for stem in &stems {
        let read = |p: String| std::fs::read(corpus.join(p)).ok();
        let (Some(msb), Some(bsi), Some(bor)) = (
            read(format!("skinning/b20/{stem}.msb")),
            read(format!("skinning/b20/{stem}.bsi")),
            read(format!("animation/{stem}.bor")),
        ) else {
            continue;
        };
        let (Ok(doc), Ok(bsi), Ok(bor)) = (
            MsbDocument::parse(&msb),
            BsiDocument::parse(&bsi),
            BorDocument::parse(&bor),
        ) else {
            continue;
        };
        let skeleton = Skeleton::from_bor(&bor);
        if !shown_names && std::env::var_os("NAMES").is_some() {
            shown_names = true;
            for (i, b) in skeleton.bones.iter().enumerate() {
                println!("{i:3} {}", b.name);
            }
        }
        let Ok(binding) = SkinBinding::from_bsi(&bsi, doc.submesh_count()) else {
            continue;
        };
        let (mesh, _): (Mesh, _) = Mesh::from_msb(&doc, stem.clone(), Some((&binding, &skeleton)));
        let Some(skin) = &mesh.skin else { continue };
        // DETAIL=<stem>: per submesh, the bones carrying the weight and the height range.
        if std::env::var("DETAIL").is_ok_and(|d| d == *stem) {
            for (si, sm) in mesh.submeshes.iter().enumerate() {
                let mut verts = std::collections::BTreeSet::new();
                for &i in &mesh.indices[sm.first_index..sm.first_index + sm.index_count] {
                    verts.insert(i);
                }
                let mut usage: std::collections::BTreeMap<u32, f32> = Default::default();
                let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                for &v in &verts {
                    let s = skin[v as usize];
                    for (b, w) in s.bone.iter().zip(s.weight) {
                        *usage.entry(*b).or_default() += w;
                    }
                    let z = mesh.vertices[v as usize].position[2];
                    lo = lo.min(z);
                    hi = hi.max(z);
                }
                let mut by: Vec<_> = usage.into_iter().collect();
                by.sort_by(|a, b| b.1.total_cmp(&a.1));
                let text: Vec<String> = by
                    .iter()
                    .take(8)
                    .map(|(b, w)| format!("{}:{:.0}", skeleton.bones[*b as usize].name, w))
                    .collect();
                println!(
                    "  [{si}] {} verts z {lo:.2}..{hi:.2} tex {:?} | {}",
                    verts.len(),
                    doc.submeshes[si].material_texture_name(),
                    text.join(", ")
                );
            }
        }
        let cloth: Vec<bool> = skeleton
            .bones
            .iter()
            .map(|b| is_cloth_bone(&b.name))
            .collect();
        if !cloth.iter().any(|c| *c) {
            continue;
        }
        let mut per_sub = Vec::new();
        let mut cloth_verts = 0;
        for (si, sm) in mesh.submeshes.iter().enumerate() {
            let mut verts = std::collections::BTreeSet::new();
            for &i in &mesh.indices[sm.first_index..sm.first_index + sm.index_count] {
                verts.insert(i);
            }
            let heavy = verts
                .iter()
                .filter(|&&v| {
                    let s = skin[v as usize];
                    let w: f32 = s
                        .bone
                        .iter()
                        .zip(s.weight)
                        .filter(|(b, _)| cloth.get(**b as usize).copied().unwrap_or(false))
                        .map(|(_, w)| w)
                        .sum();
                    let t: f32 = s.weight.iter().sum();
                    t > 0.0 && w / t > 0.5
                })
                .count();
            if heavy > 0 {
                per_sub.push(format!("[{si}] {heavy}/{}", verts.len()));
                cloth_verts += heavy;
            }
        }
        if cloth_verts > 0 {
            total += 1;
            let names: Vec<&str> = skeleton
                .bones
                .iter()
                .zip(&cloth)
                .filter(|(_, c)| **c)
                .map(|(b, _)| b.name.as_str())
                .take(4)
                .collect();
            println!(
                "{stem:<44} {} verts {:5} cloth {cloth_verts:4} | {} | bones {:?}",
                skeleton.bones.len(),
                mesh.vertices.len(),
                per_sub.join(" "),
                names
            );
        }
    }
    println!("{total} meshes with cloth-weighted vertices");
}
