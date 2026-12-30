// SPDX-License-Identifier: GPL-3.0-or-later
//! The glTF helpers are public: a small HD mesh is written, split, read back through the
//! `read_*` helpers and re-wrapped, so every newly public item is exercised from outside the
//! crate through `sf_assets::gltf::...`, not through a private path.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::Value;
use sf_assets::gltf::{self, Bin, HdBone, HdMesh, HdSkin, HdSubMesh, HdVertex};

/// A small skinned mesh: one triangle with a texture and a skin, so the writer emits every
/// accessor kind the `read_*` helpers cover (VEC3, VEC2, u8x4, f32x4 and u32 indices).
fn sample_mesh() -> HdMesh {
    HdMesh {
        submeshes: vec![HdSubMesh {
            vertices: vec![
                HdVertex {
                    position: [0.0, 0.0, 0.0],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                },
                HdVertex {
                    position: [1.0, 0.0, 0.0],
                    normal: [0.0, 1.0, 0.0],
                    uv: [1.0, 0.0],
                },
                HdVertex {
                    position: [0.0, 0.0, 1.0],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 1.0],
                },
            ],
            indices: vec![0, 1, 2],
            texture: Some("nature_grass".to_string()),
            skin: Some(vec![
                HdSkin {
                    bone: [0, 1, 0, 0],
                    weight: [0.75, 0.25, 0.0, 0.0],
                };
                3
            ]),
            file: None,
        }],
        bones: vec![
            HdBone {
                name: "Spine1".to_string(),
            },
            HdBone {
                name: "Head".to_string(),
            },
        ],
        bounds: ([0.0, 0.0, 0.0], [1.0, 0.0, 1.0]),
    }
}

#[test]
fn the_public_container_and_accessor_helpers_read_a_written_mesh() {
    let mesh = sample_mesh();
    let glb = sf_assets::write_glb(&mesh);

    // encode_container's inverse: the two chunks come back exactly as written.
    let (json, bin) = gltf::split_container(&glb).expect("the written container splits");
    let root: Value = serde_json::from_slice(&json).expect("the JSON chunk parses");
    let views = root["bufferViews"].as_array().expect("bufferViews");
    let accessors = root["accessors"].as_array().expect("accessors");
    let prim = &root["meshes"][0]["primitives"][0];
    let attrs = &prim["attributes"];
    let accessor_of =
        |name: &str| -> usize { attrs[name].as_u64().expect("an accessor index") as usize };
    let sm = &mesh.submeshes[0];
    let positions: Vec<[f32; 3]> = sm.vertices.iter().map(|v| v.position).collect();
    let normals: Vec<[f32; 3]> = sm.vertices.iter().map(|v| v.normal).collect();
    let uvs: Vec<[f32; 2]> = sm.vertices.iter().map(|v| v.uv).collect();
    let skin = sm.skin.as_ref().expect("the sample is skinned");

    // Every accessor read back with its matching helper.
    assert_eq!(
        gltf::read_vec3(&bin, views, accessors, accessor_of("POSITION")).expect("positions"),
        positions
    );
    assert_eq!(
        gltf::read_vec3(&bin, views, accessors, accessor_of("NORMAL")).expect("normals"),
        normals
    );
    assert_eq!(
        gltf::read_vec2(&bin, views, accessors, accessor_of("TEXCOORD_0")).expect("texcoords"),
        uvs
    );
    let indices = prim["indices"].as_u64().expect("an index accessor") as usize;
    assert_eq!(
        gltf::read_u32(&bin, views, accessors, indices).expect("indices"),
        sm.indices
    );
    assert_eq!(
        gltf::read_u8x4(&bin, views, accessors, accessor_of("JOINTS_0")).expect("joints"),
        skin.iter().map(|s| s.bone).collect::<Vec<_>>()
    );
    assert_eq!(
        gltf::read_f32x4(&bin, views, accessors, accessor_of("WEIGHTS_0")).expect("weights"),
        skin.iter().map(|s| s.weight).collect::<Vec<_>>()
    );

    // accessor_bytes: the exact slice, in bytes, and the count x component tamper check.
    let position_bytes = gltf::accessor_bytes(&bin, views, accessors, accessor_of("POSITION"), 12)
        .expect("the position slice");
    assert_eq!(position_bytes.len(), positions.len() * 12);
    assert!(
        gltf::accessor_bytes(&bin, views, accessors, accessor_of("POSITION"), 8).is_err(),
        "a component size that disagrees with the bufferView is refused"
    );
    assert!(
        gltf::read_vec3(&bin, views, accessors, accessors.len()).is_err(),
        "an accessor index out of range is refused"
    );

    // min_max: known values, and the same bounds the writer stamped into the accessor.
    let (min, max) = gltf::min_max(&positions);
    assert_eq!(min, vec![0.0, 0.0, 0.0]);
    assert_eq!(max, vec![1.0, 0.0, 1.0]);
    assert_eq!(
        accessors[accessor_of("POSITION")]["min"],
        serde_json::json!(min)
    );
    assert_eq!(
        accessors[accessor_of("POSITION")]["max"],
        serde_json::json!(max)
    );
    assert_eq!(gltf::min_max(&[]), (vec![0.0; 3], vec![0.0; 3]));

    // The container is byte-identical after split and re-encode.
    assert_eq!(gltf::encode_container(&json, &bin), glb);
    let mut broken = glb.clone();
    broken[0] = 0;
    assert!(
        gltf::split_container(&broken).is_err(),
        "a container without the glTF magic is refused"
    );
}

#[test]
fn bin_appends_views_and_accessors_in_order() {
    let mut bin = Bin::default();
    let first = bin.view(&[1, 2, 3], 34962);
    let second = bin.view(&[4, 5, 6, 7], 34962);
    assert_eq!((first, second), (0, 1), "one index per appended view");
    assert_eq!(
        bin.accessor(second, 5125, "SCALAR", 1, None),
        0,
        "the first accessor's index"
    );
    let bounds = gltf::min_max(&[[1.0, 2.0, 3.0]]);
    assert_eq!(bin.accessor(first, 5126, "VEC3", 1, Some(bounds)), 1);

    // The parts are readable from outside the crate, so a caller can build its own JSON:
    // the second view starts on the 4-byte boundary after the first one's three bytes.
    assert_eq!(bin.bytes, vec![1, 2, 3, 0, 4, 5, 6, 7]);
    assert_eq!(bin.views[1]["byteOffset"], 4);
    assert_eq!(bin.views[1]["byteLength"], 4);
    assert_eq!(bin.accessors[0]["bufferView"], 1);
    assert_eq!(bin.accessors[1]["min"], serde_json::json!([1.0, 2.0, 3.0]));
}
