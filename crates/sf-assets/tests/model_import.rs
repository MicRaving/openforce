// SPDX-License-Identifier: GPL-3.0-or-later
//! A model import against the install's own data: a shipped skinned mesh is turned into an
//! [`ImportModel`] and written back through [`sf_assets::modelimport::to_msb`], bound to the same
//! shipped `.bor` skeleton — the whole conversion path on real geometry, not on a fixture
//! (`docs/spec/ASSETS-05-IMPORT.md`, ASSETS-05-5).
//!
//! Corpus-skipped: without `SPELLFORCE_CORPUS` (the unpacked tree) the test does nothing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_assets::modelimport::{self, skeleton_bone_names, ImportModel, ImportSubMesh, ImportVertex};

/// The unpacked corpus folder, when one is set and readable.
fn corpus() -> Option<PathBuf> {
    let dir = std::env::var_os("SPELLFORCE_CORPUS")?;
    let dir = PathBuf::from(dir);
    if dir.join("skinning/b20").is_dir() && dir.join("animation").is_dir() {
        Some(dir)
    } else {
        None
    }
}

/// The first shipped stem that has a skinned mesh, its palette and its skeleton.
fn a_bound_stem(corpus: &Path) -> Option<String> {
    let dir = corpus.join("skinning/b20");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.strip_suffix(".msb").map(str::to_string)
        })
        .collect();
    names.sort();
    names.into_iter().find(|stem| {
        corpus
            .join("skinning/b20")
            .join(format!("{stem}.bsi"))
            .is_file()
            && corpus
                .join("animation")
                .join(format!("{stem}.bor"))
                .is_file()
    })
}

/// The shipped mesh as an [`ImportModel`]: the palette turns each vertex's local bone indices
/// into rig bone ids, and the rig's bone names become the joints.
fn import_model_of(corpus: &Path, stem: &str) -> (ImportModel, Vec<String>) {
    let mesh =
        sf_assets::MsbDocument::load(&corpus.join("skinning/b20").join(format!("{stem}.msb")))
            .expect("the shipped mesh reads");
    let palette =
        sf_assets::BsiDocument::load(&corpus.join("skinning/b20").join(format!("{stem}.bsi")))
            .expect("the shipped palette reads");
    let bones = skeleton_bone_names(
        &std::fs::read(corpus.join("animation").join(format!("{stem}.bor")))
            .expect("the rig reads"),
    )
    .expect("the rig names its bones");

    let mut submeshes: Vec<ImportSubMesh> = Vec::new();
    for (index, sm) in mesh.submeshes.iter().enumerate() {
        let map = palette.map(index).unwrap_or_default();
        let mut joints: Vec<String> = Vec::new();
        let mut ordinals: Vec<u16> = Vec::new();
        for vertex in &sm.vertices {
            let mut slot_ordinals = [0u16; 4];
            for (slot, &weight) in vertex.weights.iter().enumerate() {
                if weight == 0 {
                    continue;
                }
                let local = usize::from(vertex.bone_indices.get(slot).copied().unwrap_or(0));
                let id = map.get(local).copied().unwrap_or(0) as usize;
                let name = bones.get(id).cloned().unwrap_or_default();
                let ordinal = match joints.iter().position(|n| n == &name) {
                    Some(at) => at,
                    None => {
                        joints.push(name);
                        joints.len() - 1
                    }
                };
                let ordinal = u16::try_from(ordinal).expect("a joint ordinal fits");
                if let Some(cell) = slot_ordinals.get_mut(slot) {
                    *cell = ordinal;
                }
            }
            ordinals.extend_from_slice(&slot_ordinals);
        }
        let mut vertices: Vec<ImportVertex> = Vec::new();
        for (at, vertex) in sm.vertices.iter().enumerate() {
            let base = at * 4;
            vertices.push(ImportVertex {
                position: vertex.position,
                normal: vertex.normal,
                uv: vertex.uv,
                joints: [
                    ordinals[base],
                    ordinals[base + 1],
                    ordinals[base + 2],
                    ordinals[base + 3],
                ],
                weights: vertex.weights.map(|w| f32::from(w) / 255.0),
            });
        }
        submeshes.push(ImportSubMesh {
            name: format!("{stem}_{index}"),
            vertices,
            indices: sm
                .triangles
                .iter()
                .flat_map(|t| t.indices.iter().map(|&i| u32::from(i)))
                .collect(),
            texture: sm.material_texture_name(),
            joints,
        });
    }
    (
        ImportModel {
            submeshes,
            warnings: Vec::new(),
        },
        bones,
    )
}

#[test]
fn a_shipped_skinned_mesh_round_trips_through_the_import() {
    let Some(corpus) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS is not set (or is not the unpacked tree)");
        return;
    };
    let Some(stem) = a_bound_stem(&corpus) else {
        println!("skip: no stem with a mesh, a palette and a rig");
        return;
    };
    let (model, bones) = import_model_of(&corpus, &stem);
    assert!(model.is_skinned(), "{stem} is a skinned mesh");
    let written = modelimport::to_msb(&model, Some(&bones)).expect("the mesh writes");
    assert!(
        written.warnings.is_empty(),
        "{stem}: {:?}",
        written.warnings
    );
    assert!(written.bones.len() <= 256, "the engine's bone limit");

    let original =
        sf_assets::MsbDocument::load(&corpus.join("skinning/b20").join(format!("{stem}.msb")))
            .expect("the shipped mesh reads");
    let written_doc = sf_assets::MsbDocument::parse(&written.msb).expect("the written mesh reads");
    assert_eq!(written_doc.submeshes.len(), original.submeshes.len());
    let (mut vertices, mut triangles) = (0usize, 0usize);
    for (a, b) in original.submeshes.iter().zip(&written_doc.submeshes) {
        assert_eq!(a.vertex_count(), b.vertex_count(), "{stem}");
        assert_eq!(a.triangle_count(), b.triangle_count(), "{stem}");
        vertices += a.vertex_count();
        triangles += a.triangle_count();
        for (x, y) in a.vertices.iter().zip(&b.vertices) {
            assert_eq!(x.position, y.position, "{stem}");
            assert_eq!(x.normal, y.normal, "{stem}");
            assert_eq!(x.uv, y.uv, "{stem}");
        }
        for (x, y) in a.triangles.iter().zip(&b.triangles) {
            assert_eq!(x.indices, y.indices, "{stem}");
        }
    }
    let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1e-6);
    assert!(close(original.bounding_box.0, written_doc.bounding_box.0));
    assert!(close(original.bounding_box.1, written_doc.bounding_box.1));
    // The closure arithmetic: the written file is the same size as the shipped one (same
    // submesh/vertex/triangle counts, the block is a fixed 206 bytes; FORMATS.md §8).
    assert_eq!(
        written.msb.len(),
        std::fs::metadata(corpus.join("skinning/b20").join(format!("{stem}.msb")))
            .expect("the shipped mesh")
            .len() as usize,
        "{stem}: the written mesh's size"
    );

    // The palette is a local-index map: the rig bone each weighted slot names must be the same in
    // the shipped mesh and in the written one, whatever order the two palettes hold.
    let written_palette =
        sf_assets::BsiDocument::parse(written.bsi.as_ref().expect("a skinned mesh has a bsi"))
            .expect("the written palette reads");
    let shipped_palette =
        sf_assets::BsiDocument::load(&corpus.join("skinning/b20").join(format!("{stem}.bsi")))
            .expect("the shipped palette reads");
    for index in 0..original.submeshes.len() {
        let (a, b) = (&original.submeshes[index], &written_doc.submeshes[index]);
        let (pa, pb) = (
            shipped_palette.map(index).unwrap_or_default(),
            written_palette.map(index).unwrap_or_default(),
        );
        for (x, y) in a.vertices.iter().zip(&b.vertices) {
            for slot in 0..4 {
                if x.weights.get(slot).copied().unwrap_or(0) == 0 {
                    continue;
                }
                let ax = usize::from(x.bone_indices.get(slot).copied().unwrap_or(0));
                let ay = usize::from(y.bone_indices.get(slot).copied().unwrap_or(0));
                assert_eq!(
                    pa.get(ax).copied().unwrap_or(u32::MAX),
                    pb.get(ay).copied().unwrap_or(u32::MAX),
                    "{stem}: submesh {index}, a weighted slot names another bone"
                );
                // The weight survives: the mesh's bytes are normalised so they sum to 255, and the
                // engine divides by their own sum (skinning.rs), so compare the shares. The
                // quantisation to 255 costs at most half a step.
                let (sx, sy): (f32, f32) = (
                    x.weights.iter().map(|&w| f32::from(w)).sum(),
                    y.weights.iter().map(|&w| f32::from(w)).sum(),
                );
                assert!(
                    sx > 0.0 && sy > 0.0,
                    "{stem}: a weighted slot with no weight"
                );
                let (a, b) = (
                    f32::from(x.weights.get(slot).copied().unwrap_or(0)) / sx,
                    f32::from(y.weights.get(slot).copied().unwrap_or(0)) / sy,
                );
                assert!(
                    (a - b).abs() <= 0.005,
                    "{stem}: a weight share moved from {a} to {b}"
                );
            }
        }
    }
    println!(
        "{stem}: {} vertices, {} triangles, {} bones used, {} bytes",
        vertices,
        triangles,
        written.bones.len(),
        written.msb.len()
    );
}

/// Every shipped skinned mesh whose rig ships round-trips: the conversion, the palette and the
/// skeleton binding hold over the whole population, not on one example.
#[test]
fn every_bound_shipped_mesh_round_trips() {
    let Some(corpus) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS is not set (or is not the unpacked tree)");
        return;
    };
    let dir = corpus.join("skinning/b20");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("the mesh folder reads")
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.strip_suffix(".msb").map(str::to_string)
        })
        .collect();
    names.sort();
    let (mut tried, mut ok, mut vertices, mut triangles) = (0usize, 0usize, 0usize, 0usize);
    let mut failures: Vec<String> = Vec::new();
    for stem in &names {
        if !dir.join(format!("{stem}.bsi")).is_file()
            || !corpus
                .join("animation")
                .join(format!("{stem}.bor"))
                .is_file()
        {
            continue;
        }
        tried += 1;
        let (model, bones) = import_model_of(&corpus, stem);
        match modelimport::to_msb(&model, Some(&bones)) {
            Ok(written) => {
                let original = sf_assets::MsbDocument::load(&dir.join(format!("{stem}.msb")))
                    .expect("shipped");
                let back = sf_assets::MsbDocument::parse(&written.msb);
                let same = back.as_ref().is_ok_and(|back| {
                    original.submeshes.len() == back.submeshes.len()
                        && original
                            .submeshes
                            .iter()
                            .zip(&back.submeshes)
                            .all(|(a, b)| {
                                a.vertex_count() == b.vertex_count()
                                    && a.triangle_count() == b.triangle_count()
                                    && a.vertices
                                        .iter()
                                        .zip(&b.vertices)
                                        .all(|(x, y)| x.position == y.position)
                            })
                        && written.msb.len()
                            == std::fs::metadata(dir.join(format!("{stem}.msb")))
                                .map(|m| m.len() as usize)
                                .unwrap_or(usize::MAX)
                });
                if same && written.warnings.is_empty() {
                    ok += 1;
                    vertices += model.vertex_count();
                    triangles += model.triangle_count();
                } else {
                    failures.push(format!("{stem}: {written:?}").chars().take(160).collect());
                }
            }
            Err(error) => failures.push(format!("{stem}: {error}")),
        }
    }
    println!("{ok}/{tried} stems round-trip: {vertices} vertices, {triangles} triangles");
    assert!(tried > 0, "no stem with a mesh, a palette and a rig");
    assert!(
        failures.is_empty(),
        "{} of {tried} stems did not round-trip: {}",
        failures.len(),
        failures.join("; ")
    );
    assert_eq!(ok, tried);
}

/// The same geometry through the real glTF container: a shipped mesh becomes our own HD `.glb`
/// (`sf_assets::gltf::write_glb`, the game's axes), and the importer reads it back and writes the
/// game's mesh again — the container path on real data, not on a fixture.
#[test]
fn a_shipped_mesh_survives_the_gltf_container() {
    use sf_assets::gltf::{write_glb, HdBone, HdMesh, HdSkin, HdSubMesh, HdVertex};

    let Some(corpus) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS is not set (or is not the unpacked tree)");
        return;
    };
    let Some(stem) = a_bound_stem(&corpus) else {
        println!("skip: no stem with a mesh, a palette and a rig");
        return;
    };
    let mesh =
        sf_assets::MsbDocument::load(&corpus.join("skinning/b20").join(format!("{stem}.msb")))
            .expect("the shipped mesh reads");
    let palette =
        sf_assets::BsiDocument::load(&corpus.join("skinning/b20").join(format!("{stem}.bsi")))
            .expect("the shipped palette reads");
    let bones = skeleton_bone_names(
        &std::fs::read(corpus.join("animation").join(format!("{stem}.bor")))
            .expect("the rig reads"),
    )
    .expect("the rig names its bones");

    let mut submeshes: Vec<HdSubMesh> = Vec::new();
    for (index, sm) in mesh.submeshes.iter().enumerate() {
        let map = palette.map(index).unwrap_or_default();
        let skin: Vec<HdSkin> = sm
            .vertices
            .iter()
            .map(|v| HdSkin {
                bone: v.bone_indices.map(|local| {
                    u8::try_from(map.get(usize::from(local)).copied().unwrap_or(0)).unwrap_or(0)
                }),
                weight: v.weights.map(|w| f32::from(w) / 255.0),
            })
            .collect();
        submeshes.push(HdSubMesh {
            vertices: sm
                .vertices
                .iter()
                .map(|v| HdVertex {
                    position: v.position,
                    normal: v.normal,
                    uv: v.uv,
                })
                .collect(),
            indices: sm
                .triangles
                .iter()
                .flat_map(|t| t.indices.iter().map(|&i| u32::from(i)))
                .collect(),
            texture: sm.material_texture_name(),
            skin: Some(skin),
            file: None,
        });
    }
    let hd = HdMesh {
        submeshes,
        bones: bones
            .iter()
            .map(|name| HdBone { name: name.clone() })
            .collect(),
        bounds: mesh.bounding_box,
    };
    let glb = write_glb(&hd);
    let model = modelimport::read_model(&glb).expect("the container reads");
    assert!(model.is_skinned());
    assert_eq!(model.joint_names(), bones);
    let written = modelimport::to_msb(&model, Some(&bones)).expect("the mesh writes");
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);

    let back = sf_assets::MsbDocument::parse(&written.msb).expect("the written mesh reads");
    assert_eq!(back.submeshes.len(), mesh.submeshes.len());
    for (a, b) in mesh.submeshes.iter().zip(&back.submeshes) {
        assert_eq!(a.vertex_count(), b.vertex_count(), "{stem}");
        assert_eq!(a.triangle_count(), b.triangle_count(), "{stem}");
        for (x, y) in a.vertices.iter().zip(&b.vertices) {
            // The container is our own HD schema, so its frame is the game's already.
            assert_eq!(x.position, y.position, "{stem}");
            assert_eq!(x.normal, y.normal, "{stem}");
            assert_eq!(x.uv, y.uv, "{stem}");
        }
        for (x, y) in a.triangles.iter().zip(&b.triangles) {
            assert_eq!(x.indices, y.indices, "{stem}");
        }
    }
    println!(
        "{stem}: {} bytes of glTF in, {} bytes of mesh out",
        glb.len(),
        written.msb.len()
    );
}
