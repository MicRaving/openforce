// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures of a figure's head: four views (front, side, back, other side) and the UV chart over
//! the texture. `head_view out_dir stem...` with `SPELLFORCE_CORPUS` set. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use sf_face::plot::Canvas;
use sf_face::preview::{render, PreviewMesh, Texture, View};
use std::path::PathBuf;

fn main() {
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().unwrap());
    std::fs::create_dir_all(&out).unwrap();
    for stem in args {
        let msb = MsbDocument::load(&corpus.join(format!("skinning/b20/{stem}.msb"))).unwrap();
        let bsi = BsiDocument::load(&corpus.join(format!("skinning/b20/{stem}.bsi"))).unwrap();
        let names = BorDocument::load(&corpus.join(format!("animation/{stem}.bor")))
            .map(|b| b.bone_names())
            .unwrap_or_default();
        let mut sheet = Canvas::new(512 * 5, 512, [20, 20, 20, 255]);
        let mut mesh = PreviewMesh::default();
        let mut tex_name = None;
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for (s, sub) in msb.submeshes.iter().enumerate() {
            let map = bsi.map(s).unwrap_or(&[]);
            let on_head = sub
                .vertices
                .iter()
                .filter(|v| {
                    let k = (0..4).max_by_key(|&k| v.weights[k]).unwrap();
                    let id = map.get(v.bone_indices[k] as usize).copied().unwrap_or(9999);
                    names.get(id as usize).is_some_and(|n| n.ends_with(" Head"))
                })
                .count();
            if on_head * 3 < sub.vertex_count() && on_head < 40 {
                continue;
            }
            tex_name = tex_name.or(sub.material_texture_name());
            let base = mesh.positions.len() as u32;
            for v in &sub.vertices {
                mesh.positions.push(v.position);
                mesh.uvs.push(v.uv);
            }
            for t in &sub.triangles {
                mesh.triangles.push(t.indices.map(|i| base + u32::from(i)));
            }
        }
        for p in &mesh.positions {
            if p[2] > 1.2 {
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
        }
        let tex = tex_name.as_ref().and_then(|n| {
            let bytes = std::fs::read(corpus.join(format!("texture/{n}.dds"))).ok()?;
            sf_image::decode_dds(&bytes).ok()
        });
        let t = tex.as_ref().map(|d| Texture {
            width: d.width,
            height: d.height,
            rgba: &d.pixels,
        });
        // The head region only: the top 0.3 units of the mesh.
        let centre = [0.0, 0.0, hi[2] - 0.13];
        for (i, az) in [0.0f32, 90.0, 180.0, 270.0].iter().enumerate() {
            let view = View {
                azimuth_deg: *az,
                centre,
                half_extent: 0.16,
            };
            let pic = render(&mesh, t.as_ref(), view, 512, true);
            blit(&mut sheet, &pic, i as u32 * 512);
            sheet.text(
                i as i32 * 512 + 8,
                8,
                3,
                &format!("AZ {az}"),
                [255, 255, 0, 255],
            );
        }
        if let Some(d) = &tex {
            let mut uv = Canvas::new(512, 512, [0, 0, 0, 255]);
            for y in 0..512u32 {
                for x in 0..512u32 {
                    let sx = x * d.width / 512;
                    let sy = y * d.height / 512;
                    let i = ((sy * d.width + sx) * 4) as usize;
                    uv.put(
                        x as i32,
                        y as i32,
                        [d.pixels[i], d.pixels[i + 1], d.pixels[i + 2], 255],
                    );
                }
            }
            for tri in &mesh.triangles {
                for k in 0..3 {
                    let a = mesh.uvs[tri[k] as usize];
                    let b = mesh.uvs[tri[(k + 1) % 3] as usize];
                    uv.line(
                        a[0] * 512.0,
                        a[1] * 512.0,
                        b[0] * 512.0,
                        b[1] * 512.0,
                        [0, 255, 0, 120],
                    );
                }
            }
            blit(&mut sheet, &uv, 4 * 512);
        }
        println!(
            "{stem}: {} verts {} tris tex {:?} head box {lo:?}..{hi:?}",
            mesh.positions.len(),
            mesh.triangles.len(),
            tex_name
        );
        std::fs::write(out.join(format!("{stem}.png")), sheet.to_png().unwrap()).unwrap();
    }
}

fn blit(dst: &mut Canvas, src: &Canvas, x0: u32) {
    for y in 0..src.height {
        for x in 0..src.width {
            let i = ((y * src.width + x) * 4) as usize;
            let p = &src.pixels[i..i + 4];
            dst.put((x0 + x) as i32, y as i32, [p[0], p[1], p[2], 255]);
        }
    }
}
