// SPDX-License-Identifier: GPL-3.0-or-later
//! Find the face rig of figure meshes and write the rig and its review sheet.
//! `face_rig out_dir stem...` with `SPELLFORCE_CORPUS` set. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use sf_face::head::HeadMesh;
use sf_face::landmarks::find_rig;
use sf_face::preview::Texture;
use sf_face::track::fnv1a64;
use std::path::PathBuf;

fn main() {
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().unwrap());
    std::fs::create_dir_all(&out).unwrap();
    for stem in args {
        let msb_bytes = std::fs::read(corpus.join(format!("skinning/b20/{stem}.msb"))).unwrap();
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
        match find_rig(&stem, fnv1a64(&msb_bytes), &head, t.as_ref()) {
            Ok(rig) => {
                let l = &rig.landmarks;
                println!(
                    "{stem}: head verts {} width {:.3} conf eye {:.2} mouth {:.2} chin {:.2}",
                    head.head_vertex_count(),
                    rig.head_width,
                    l.eye_left.confidence,
                    l.mouth_centre.confidence,
                    l.chin.confidence
                );
                std::fs::write(out.join(format!("{stem}.facerig")), rig.to_json().unwrap())
                    .unwrap();
                let sheet = sf_face::sheet::rig_sheet(&head, &rig, t.as_ref());
                std::fs::write(out.join(format!("{stem}.png")), sheet.to_png().unwrap()).unwrap();
                // `REFINE=1`: the sheet of the locally refined head too (WP-F7).
                if std::env::var_os("REFINE").is_some() {
                    let (fine, r) = sf_face::refine::refine_head(&head, &rig);
                    let moved = |h: &HeadMesh| {
                        let b = sf_face::shapes::BakedShapes::bake(
                            &rig,
                            &h.positions,
                            Some(&h.head_weight),
                        );
                        b.moved_vertices()
                    };
                    println!(
                        "   refined: +{} vertices ({} -> {}), {} -> {} triangles; vertices the shapes move {} -> {}",
                        r.added(),
                        head.positions.len(),
                        fine.positions.len(),
                        head.triangles.len(),
                        fine.triangles.len(),
                        moved(&head),
                        moved(&fine)
                    );
                    let sheet = sf_face::sheet::rig_sheet(&fine, &rig, t.as_ref());
                    std::fs::write(
                        out.join(format!("{stem}_refined.png")),
                        sheet.to_png().unwrap(),
                    )
                    .unwrap();
                }
            }
            Err(e) => println!("{stem}: no rig: {e:?}"),
        }
    }
}
