// SPDX-License-Identifier: GPL-3.0-or-later
//! Landmark review for stage S4 (FACE-02-23): `s4lm <out_dir> <stem>...` with `SPELLFORCE_CORPUS`
//! set. Per head it prints the finder's outcome and writes `<stem>_views.png` (the head-bone
//! triangles with their paint from the front, the left, behind and the right: is there a face, and
//! where does it look?) and, when a rig is found, `<stem>_rig.png` (FACE-01's review sheet: the
//! landmarks on the neutral face, the shapes, jaw open). A tool, not a gate; it writes
//! game-derived pictures, so point it under `target\`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use sf_face::head::HeadMesh;
use sf_face::landmarks::find_rig;
use sf_face::plot::Canvas;
use sf_face::preview::{render, PreviewMesh, Texture, View};
use sf_face::track::fnv1a64;
use std::path::PathBuf;

const CELL: u32 = 320;

fn turn(p: [f32; 3], deg: f32) -> [f32; 3] {
    let (s, c) = deg.to_radians().sin_cos();
    [c * p[0] - s * p[1], s * p[0] + c * p[1], p[2]]
}

/// The head and the rig turned by `deg` about the vertical (the face then looks along -y).
fn canonical(
    head: &HeadMesh,
    rig: &sf_face::rig::FaceRig,
    deg: f32,
) -> (HeadMesh, sf_face::rig::FaceRig) {
    let mut h = head.clone();
    for p in &mut h.positions {
        *p = turn(*p, deg);
    }
    let mut r = rig.clone();
    let l = &mut r.landmarks;
    for m in [
        &mut l.nose_tip,
        &mut l.chin,
        &mut l.mouth_centre,
        &mut l.mouth_left,
        &mut l.mouth_right,
        &mut l.upper_lip,
        &mut l.lower_lip,
        &mut l.eye_left,
        &mut l.eye_right,
        &mut l.jaw_pivot,
    ] {
        m.pos = turn(m.pos, deg);
    }
    r.frame.right = turn(r.frame.right, deg);
    r.frame.forward = turn(r.frame.forward, deg);
    (h, r)
}

fn main() {
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").expect("SPELLFORCE_CORPUS"));
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    for stem in args {
        let Ok(msb_bytes) = std::fs::read(corpus.join(format!("skinning/b20/{stem}.msb"))) else {
            println!("{stem}: no msb");
            continue;
        };
        let msb = MsbDocument::parse(&msb_bytes).unwrap();
        let bsi = BsiDocument::load(&corpus.join(format!("skinning/b20/{stem}.bsi"))).unwrap();
        let bor = BorDocument::load(&corpus.join(format!("animation/{stem}.bor"))).unwrap();
        let head = HeadMesh::extract(&msb, &bsi, &bor);
        let tex = head.face_texture.as_ref().and_then(|n| {
            let bytes = std::fs::read(corpus.join(format!("texture/{n}.dds"))).ok()?;
            sf_image::decode_dds(&bytes).ok()
        });
        let t = tex.as_ref().map(|d| Texture {
            width: d.width,
            height: d.height,
            rgba: &d.pixels,
        });
        let full = std::env::var_os("FULL").is_some();
        let w = |i: u32| head.head_weight.get(i as usize).copied().unwrap_or(0.0);
        let mesh = PreviewMesh {
            positions: head.positions.clone(),
            uvs: head.uvs.clone(),
            triangles: head
                .triangles
                .iter()
                .filter(|t| full || (w(t[0]) + w(t[1]) + w(t[2])) / 3.0 >= 0.5)
                .copied()
                .collect(),
        };
        let Some((lo, hi)) = head.head_box() else {
            println!("{stem}: no head box");
            continue;
        };
        let centre = sf_face::v3::scale(sf_face::v3::add(lo, hi), 0.5);
        let half = 0.55 * (hi[2] - lo[2]).max(hi[0] - lo[0]).max(hi[1] - lo[1]);
        let mut sheet = Canvas::new(4 * CELL, CELL + 24, [16, 16, 18, 255]);
        sheet.text(6, 4, 3, &stem, [255, 255, 255, 255]);
        for (k, az) in [0.0f32, 90.0, 180.0, 270.0].iter().enumerate() {
            let view = View {
                azimuth_deg: *az,
                centre,
                half_extent: half,
            };
            let pic = render(&mesh, t.as_ref(), view, CELL, false);
            for y in 0..CELL {
                for x in 0..CELL {
                    let i = ((y * CELL + x) * 4) as usize;
                    if let Some(&[r, g, b, _]) = pic.pixels.get(i..i + 4) {
                        sheet.put(
                            (k as u32 * CELL + x) as i32,
                            (y + 24) as i32,
                            [r, g, b, 255],
                        );
                    }
                }
            }
            sheet.text(
                k as i32 * CELL as i32 + 6,
                30,
                2,
                &format!("az {az}"),
                [255, 255, 0, 255],
            );
        }
        std::fs::write(
            out.join(format!("{stem}_views.png")),
            sheet.to_png().unwrap(),
        )
        .unwrap();
        // `GRID=1`: the head from the front at 640 px with a 32 px grid (labels every 64 px),
        // to read landmark pixels off; `PICK="eye_left:x,y;..."` maps those pixels back to
        // bind positions and texture coordinates and prints the override's `landmarks`.
        const BIG: u32 = 640;
        let front = View {
            azimuth_deg: 0.0,
            centre,
            half_extent: half,
        };
        if std::env::var_os("GRID").is_some() {
            let mut pic = render(&mesh, t.as_ref(), front, BIG, false);
            for k in (0..BIG).step_by(32) {
                let a = if k % 64 == 0 { 140 } else { 60 };
                for i in 0..BIG {
                    pic.put(k as i32, i as i32, [255, 255, 0, a]);
                    pic.put(i as i32, k as i32, [255, 255, 0, a]);
                }
                if k % 64 == 0 {
                    pic.text(k as i32 + 2, 2, 1, &k.to_string(), [255, 255, 0, 255]);
                    pic.text(2, k as i32 + 2, 1, &k.to_string(), [255, 255, 0, 255]);
                }
            }
            std::fs::write(out.join(format!("{stem}_grid.png")), pic.to_png().unwrap()).unwrap();
        }
        if let Ok(spec) = std::env::var("PICK") {
            let g = sf_face::preview::rasterize(&mesh, front, BIG);
            let mut parts = Vec::new();
            for item in spec.split(';').filter(|s| !s.is_empty()) {
                let (name, xy) = item.split_once(':').unwrap();
                let (x, y) = xy.split_once(',').unwrap();
                let (x, y): (i32, i32) = (x.trim().parse().unwrap(), y.trim().parse().unwrap());
                let Some((tri, b)) = g.at(x, y) else {
                    println!("   {name}: pixel {x},{y} not on the head");
                    continue;
                };
                let p = sf_face::preview::pos_at(&mesh, tri, b).unwrap();
                parts.push(format!(
                    "\"{name}\": {{ \"pos\": [{:.4}, {:.4}, {:.4}] }}",
                    p[0], p[1], p[2]
                ));
            }
            println!("   \"landmarks\": {{ {} }}", parts.join(", "));
        }
        let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
        // Head geometry and texture, to tell a twin (a ghost and its living figure) apart.
        let geo: Vec<u8> = head
            .positions
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .chain(
                head.triangles
                    .iter()
                    .flatten()
                    .flat_map(|i| i.to_le_bytes()),
            )
            .collect();
        println!(
            "{stem}: geometry {:016x} texture {:?}",
            fnv1a64(&geo),
            head.face_texture
        );
        match find_rig(&stem, fnv1a64(&msb_bytes), &head, t.as_ref()) {
            Ok(rig) => {
                let l = &rig.landmarks;
                println!(
                    "{stem}: rig v{} verts {} box {:.3?} width {:.3} conf eye {:.2} mouth {:.2} chin {:.2} tex {}",
                    rig.finder_version,
                    head.head_vertex_count(),
                    size,
                    rig.head_width,
                    l.eye_left.confidence,
                    l.mouth_centre.confidence,
                    l.chin.confidence,
                    t.is_some()
                );
                let q = sf_face::landmarks::Proportions::of(&rig);
                println!(
                    "   prop asym {:.2} eyes {:.2} mouth {:.2} nose-eyes {:.2} nose-mouth {:.2}",
                    q.asymmetry,
                    q.eyes_above_nose,
                    q.mouth_below_nose,
                    q.nose_before_eyes,
                    q.nose_before_mouth
                );
                // A turned rig (FACE-02-23) is drawn in its own frame: head and rig turned so
                // the face looks along -y.
                let f = rig.frame.forward;
                let deg = (-f[0]).atan2(-f[1]).to_degrees();
                if deg.abs() > 0.5 {
                    println!("   turned {deg:.0} deg");
                }
                let (head, rig) = canonical(&head, &rig, deg);
                let sheet = sf_face::sheet::rig_sheet(&head, &rig, t.as_ref());
                std::fs::write(out.join(format!("{stem}_rig.png")), sheet.to_png().unwrap())
                    .unwrap();
            }
            Err(e) => println!(
                "{stem}: no rig {e:?} verts {} box {:.3?} tex {}",
                head.head_vertex_count(),
                size,
                t.is_some()
            ),
        }
    }
}
