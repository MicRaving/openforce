// SPDX-License-Identifier: GPL-3.0-or-later
//! A made-up face through the whole of [`make`]: a bulging plate with painted lips and eyes, and a
//! fitted face of the same form whose lower lip follows a jaw.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::gltf::{HdBone, HdMesh, HdSkin, HdSubMesh, HdVertex};
use sf_face::head_asset::{
    read_glb, write_glb_packed, HeadAsset, HeadPrimitive, HeadTarget, HeadTexture, Hide, PartKind,
    TargetDelta,
};
use sf_face::synth::shape_index;

use super::head::{jaw_turn, make, outward, Picture};
use super::lines::Spec;
use super::maths::{scale, P};
use crate::export::Exported;
use crate::host::Image;
use crate::ict::Part;

const LIPS: i32 = 1640;
const HINGE: [f64; 3] = [0.0, 1700.0, 17.0];

/// The face's place at millimetres (across, up).
fn bulge(z: i32, y: i32) -> P {
    let (z, y) = (f64::from(z) * 0.001, f64::from(y) * 0.001);
    [0.1 - 2.0 * z * z - (y - 1.68) * (y - 1.68), y, z]
}

fn spec() -> Spec {
    Spec::read(&serde_json::json!({
        "lips": [[-20, 1640], [0, 1640], [20, 1640]],
        "eyes": [
            {"left": true, "up": [[18, 1700], [30, 1705], [42, 1700]],
             "low": [[18, 1699], [30, 1696], [42, 1699]]},
            {"left": false, "up": [[-42, 1700], [-30, 1705], [-18, 1700]],
             "low": [[-42, 1699], [-30, 1696], [-18, 1699]]},
        ],
        "hinge": HINGE,
    }))
    .unwrap()
}

fn model() -> HdMesh {
    let (zs, ys): (Vec<i32>, Vec<i32>) = (
        (-90..=90).step_by(6).collect(),
        (1586..=1790).step_by(6).collect(),
    );
    let n = zs.len() as u32;
    let mut vertices = Vec::new();
    for y in &ys {
        for z in &zs {
            vertices.push(HdVertex {
                position: outward(bulge(*z, *y)),
                normal: outward([1.0, 0.0, 0.0]),
                uv: [*z as f32 / 200.0, *y as f32 / 2000.0],
            });
        }
    }
    let mut indices = Vec::new();
    for r in 0..ys.len() as u32 - 1 {
        for c in 0..n - 1 {
            let i = r * n + c;
            indices.extend([i, i + 1, i + n, i + 1, i + n + 1, i + n]);
        }
    }
    let skin = HdSkin {
        bone: [1, 0, 0, 0],
        weight: [1.0, 0.0, 0.0, 0.0],
    };
    HdMesh {
        submeshes: vec![HdSubMesh {
            skin: Some(vec![skin; vertices.len()]),
            vertices,
            indices,
            texture: None,
            file: None,
        }],
        bones: ["body", "head"].map(|n| HdBone { name: n.into() }).to_vec(),
        bounds: ([-1.0; 3], [2.0; 3]),
    }
}

fn primitive(part: PartKind, place: &[P], indices: Vec<u32>, falls: &[f64]) -> HeadPrimitive {
    let n = place.len();
    let deltas = place.iter().zip(falls).enumerate();
    let deltas = deltas.filter(|(_, (_, f))| **f > 0.0);
    HeadPrimitive {
        part,
        positions: place.iter().map(|p| outward(*p)).collect(),
        normals: vec![outward([1.0, 0.0, 0.0]); n],
        uvs: vec![[0.5; 2]; n],
        joints: vec![[0; 4]; n],
        weights: vec![[1.0, 0.0, 0.0, 0.0]; n],
        indices,
        base_colour: Some(0),
        normal_map: None,
        colour_factor: [1.0; 4],
        targets: vec![HeadTarget {
            shape: shape_index("jawOpen").unwrap(),
            deltas: deltas
                .map(|(i, (p, f))| TargetDelta {
                    vertex: i as u32,
                    position: outward(scale(jaw_turn(HINGE, *p), *f)),
                    normal: [0.0; 3],
                })
                .collect(),
        }],
    }
}

/// The first template vertex of a part.
fn first(part: Part) -> u32 {
    (0..100_000).find(|v| Part::of_vertex(*v) == part).unwrap()
}

fn fitted() -> Exported {
    // Two sheets that meet at the lip line: one there but between the mouth's corners.
    let (mut place, mut source, mut falls, mut indices) = (vec![], vec![], vec![], vec![]);
    let zs: Vec<i32> = (-60..=60).step_by(4).collect();
    let n = zs.len() as u32;
    for (low, ys) in [
        (true, (1600..=LIPS).step_by(4)),
        (false, (LIPS..=1760).step_by(4)),
    ] {
        let base = place.len() as u32;
        let rows = ys.clone().count() as u32;
        for y in ys {
            for z in &zs {
                let mouth = z.abs() < 20;
                let seam = y == LIPS && !mouth;
                let id = (y - 1600) / 4 * 31 + (z + 60) / 4;
                source.push(if low && y == LIPS && mouth {
                    id + 5000
                } else {
                    id
                } as u32);
                place.push(bulge(*z, y));
                let side = 1.0 - f64::from((z.abs() - 20).clamp(0, 40)) / 40.0;
                falls.push(match (seam, low) {
                    (true, _) => 0.4 * side,
                    (_, true) => side,
                    _ => 0.0,
                });
            }
        }
        for r in 0..rows - 1 {
            for c in 0..n - 1 {
                let i = base + r * n + c;
                indices.extend([i, i + 1, i + n, i + 1, i + n + 1, i + n]);
            }
        }
    }
    let quad = |y: f64, high: f64| -> Vec<P> {
        [
            (-0.004, y),
            (0.004, y),
            (-0.004, y + high),
            (0.004, y + high),
        ]
        .map(|(z, y)| [0.09, y, z])
        .to_vec()
    };
    let teeth = [quad(1.642, 0.008), quad(1.630, 0.008)].concat();
    let corners = vec![0, 1, 2, 1, 3, 2, 4, 5, 6, 5, 7, 6];
    let of = |part: Part, n: u32| (first(part)..first(part) + n).collect::<Vec<u32>>();
    let gums = quad(1.62, 0.01);
    let primitives = vec![
        primitive(PartKind::Skin, &place, indices, &falls),
        primitive(
            PartKind::Teeth,
            &teeth,
            corners,
            &[0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
        ),
        primitive(PartKind::Mouth, &gums, vec![0, 1, 2, 1, 3, 2], &[1.0; 4]),
    ];
    Exported {
        asset: HeadAsset {
            host: "figure_test".into(),
            hide: Hide::HeadWeight(0.5),
            joints: vec!["head".into()],
            inverse_bind: Vec::new(),
            primitives,
            cut: None,
            textures: vec![HeadTexture {
                width: 1,
                height: 1,
                rgba: vec![230, 220, 200, 255],
            }],
            ignored_targets: Vec::new(),
        },
        sources: vec![source, of(Part::Teeth, 8), of(Part::GumsTongue, 4)],
        strip: None,
        head_width: 0.15,
        notes: String::new(),
    }
}

fn made() -> (HdMesh, HeadAsset) {
    let mesh = model();
    let paint = Image {
        width: 1,
        height: 1,
        rgba: vec![200, 150, 120, 255],
    };
    let picture = Picture {
        image: &paint,
        cuts_out: true,
    };
    let head = make("figure_test", &spec(), &mesh, &[Some(picture)], &fitted()).unwrap();
    (mesh, head)
}

/// A shape's way of every vertex of a list, in (ahead, up, across).
fn way(targets: &[HeadTarget], shape: &str, n: usize) -> Vec<P> {
    let shape = shape_index(shape).unwrap();
    let mut out = vec![[0.0; 3]; n];
    for d in targets
        .iter()
        .filter(|t| t.shape == shape)
        .flat_map(|t| &t.deltas)
    {
        out[d.vertex as usize] = super::head::inward(d.position);
    }
    out
}

#[test]
fn the_lips_part_and_the_cheeks_hold() {
    let (mesh, head) = made();
    let skin = &head.cut.as_ref().unwrap().skins[0];
    let sub = &mesh.submeshes[0];
    let place: Vec<P> = skin
        .corners
        .iter()
        .map(|c| {
            let t = sub.indices.as_chunks::<3>().0[c.triangle as usize];
            let mut p = [0.0; 3];
            for (i, w) in t.iter().zip(c.weights()) {
                let q = super::head::inward(sub.vertices[*i as usize].position);
                p = super::maths::add(p, scale(q, f64::from(w)));
            }
            p
        })
        .collect();
    let open = way(&skin.targets, "jawOpen", place.len());
    let (mut still, mut fallen) = (0, 0);
    for (p, d) in place.iter().zip(&open) {
        if (p[1] - 1.64).abs() < 2e-4 && p[2].abs() < 0.010 {
            if d[1] < -0.015 {
                fallen += 1;
            } else {
                assert!(d[1].abs() < 0.006, "an upper lip that falls {d:?}");
                still += 1;
            }
        }
        if p[1] > 1.72 {
            assert!(d[1].abs() < 0.002, "the brow opens with the jaw");
        }
    }
    assert!(still > 5 && fallen > 5, "{still} {fallen}");
    // The eye's paint turns to the side the figure looks to.
    let look = way(&skin.targets, "eyeLookOut_L", place.len());
    let most = look.iter().map(|d| d[2]).fold(0.0, f64::max);
    assert!(most > 0.003 && look.iter().all(|d| d[2] >= 0.0));
}

#[test]
fn a_lid_closes_over_its_eye_and_the_mouth_starts_at_the_lips() {
    let (_, head) = made();
    let of = |kind| head.primitives.iter().filter(move |p| p.part == kind);
    assert_eq!(of(PartKind::Lid).count(), 2);
    let lid = of(PartKind::Lid).next().unwrap();
    let blink = way(&lid.targets, "eyeBlink_L", lid.positions.len());
    for (p, d) in lid.positions.iter().zip(&blink) {
        let p = super::head::inward(*p);
        let y = p[1] + d[1];
        assert!((1.695..=1.7051).contains(&y), "{y}");
    }
    let low = blink.iter().map(|d| d[1]).fold(0.0, f64::min);
    assert!(low < -0.009, "{low}");

    let pocket = of(PartKind::Mouth).next().unwrap();
    let n = pocket.positions.len() / 17;
    for i in 0..n {
        let last = 16 * n + i;
        let (a, b) = (pocket.positions[i], pocket.positions[last]);
        assert_eq!(a, b, "shut at rest");
    }
    let open = way(&pocket.targets, "jawOpen", 17 * n);
    assert!(open[16 * n + n / 2][1] < -0.015 && open[n / 2][1].abs() < 0.006);
    assert_eq!(of(PartKind::Teeth).count(), 2);
    let head_bone = |p: &HeadPrimitive| p.joints.iter().all(|j| j[0] == 1);
    assert!(head.primitives.iter().all(head_bone));
}

#[test]
fn what_is_not_replaced_does_not_move_and_the_file_reads_back() {
    let (mesh, head) = made();
    let Hide::Triangles {
        ranges,
        host_triangles,
    } = &head.hide
    else {
        panic!("a list of triangles");
    };
    let all = mesh.submeshes[0].indices.len() / 3;
    assert_eq!(*host_triangles, Some(all as u32));
    let hidden: u32 = ranges.iter().map(|r| r[2]).sum();
    assert!(hidden > 50 && (hidden as usize) < all);
    // The corners on the edge of the hidden piece keep their place and their light.
    let is_hidden = |t: u32| ranges.iter().any(|r| (r[1]..r[1] + r[2]).contains(&t));
    let tris = mesh.submeshes[0].indices.as_chunks::<3>().0;
    let mut stays = vec![false; mesh.submeshes[0].vertices.len()];
    for (_, t) in tris.iter().enumerate().filter(|t| !is_hidden(t.0 as u32)) {
        t.iter().for_each(|i| stays[*i as usize] = true);
    }
    let skin = &head.cut.as_ref().unwrap().skins[0];
    for d in skin.targets.iter().flat_map(|t| &t.deltas) {
        let c = skin.corners[d.vertex as usize];
        let on = tris[c.triangle as usize].iter().zip(c.weights());
        let mut used = on.filter(|(_, w)| *w > 0.0);
        let (first, more) = (used.next().unwrap(), used.next());
        assert!(
            more.is_some() || !stays[*first.0 as usize],
            "a delta where a staying triangle has none: {d:?}"
        );
    }
    let at_the_edge = |c: &sf_face::head_asset::HostCorner| {
        let on = tris[c.triangle as usize].iter().zip(c.weights());
        let mut one = on.filter(|(i, w)| *w == 1.0 && stays[**i as usize]);
        one.next().is_some()
    };
    assert!(
        skin.corners.iter().any(at_the_edge),
        "the piece has an edge"
    );
    let back = read_glb(&write_glb_packed(&head).unwrap()).unwrap();
    assert_eq!(back.cut.as_ref().unwrap().skins[0].corners, skin.corners);
    assert_eq!(back.hide, head.hide);
    assert_eq!(back.primitives.len(), head.primitives.len());
}

#[test]
fn a_picture_of_the_head_shows_its_skin() {
    let (mesh, head) = made();
    let shown = super::as_primitives(&head, &mesh, &[None]);
    assert!(shown.cut.is_none());
    assert_eq!(shown.primitives.len(), head.primitives.len() + 1);
    let (skin, cut) = (
        shown.primitives.last().unwrap(),
        &head.cut.as_ref().unwrap().skins[0],
    );
    assert_eq!(skin.positions.len(), cut.corners.len());
    let high = skin.positions.iter().map(|p| p[2]).fold(f32::MIN, f32::max);
    assert!((1.7..1.8).contains(&high), "{high}");
}

#[test]
fn a_face_elsewhere_is_no_head() {
    let mesh = model();
    let far = Spec {
        lips: vec![[-20.0, 900.0], [0.0, 900.0], [20.0, 900.0]],
        ..spec()
    };
    assert!(make("figure_test", &far, &mesh, &[None], &fitted()).is_err());
    assert!(make("figure_test", &spec(), &mesh, &[], &fitted()).is_err());
}
