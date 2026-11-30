// SPDX-License-Identifier: GPL-3.0-or-later
//! Every submesh of a library mesh, one line each: its index count, the texture and the
//! material block's mode/opacity/flags bytes, and the submesh's own bounding box in mesh space
//! (z up). `mesh_dump name...` with `SPELLFORCE_INSTALL` set. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::MsbDocument;
use sf_render::scene::Mesh;
use sf_render::Art;
use std::path::PathBuf;

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--selfillum`: every mesh whose material blocks carry a non-zero self-illumination word
    // (`0xA6..0xA8`), counted (the day wash check: RENDER-01-03 / -30).
    if args.iter().any(|a| a == "--selfillum") {
        let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
        let mut names: Vec<String> = std::fs::read_dir(corpus.join("mesh"))
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".msb"))
            .collect();
        names.sort();
        let mut meshes = 0usize;
        let mut blocks = 0usize;
        let mut nonzero = 0usize;
        let mut shown = 0usize;
        for n in &names {
            let Some(bytes) = art.read(&format!("mesh/{n}")) else {
                continue;
            };
            let Ok(doc) = MsbDocument::parse(&bytes) else {
                continue;
            };
            meshes += 1;
            for sm in &doc.submeshes {
                blocks += 1;
                let word = [
                    sm.material_raw.get(0xA6).copied().unwrap_or(0),
                    sm.material_raw.get(0xA7).copied().unwrap_or(0),
                    sm.material_raw.get(0xA8).copied().unwrap_or(0),
                ];
                if word.iter().any(|&v| v != 0) {
                    nonzero += 1;
                    if shown < 20 {
                        println!(
                            "{n}: {:?} tex {:?}",
                            word,
                            sm.material_texture_name().unwrap_or_default()
                        );
                        shown += 1;
                    }
                }
            }
        }
        println!("{nonzero} of {blocks} blocks in {meshes} meshes carry a self-illum word");
        return;
    }
    // `--mips NAME...`: the mean alpha of a texture's mip chain, and the share of its texels the
    // shadow pass's 0.5 alpha test keeps per mip (the shadow of a cut-out card goes solid when a
    // mip's mean passes 0.5).
    if let Some(at) = args.iter().position(|a| a == "--mips") {
        for name in &args[at + 1..] {
            let Some(tex) = art.decoded_texture(name) else {
                println!("{name}: no texture");
                continue;
            };
            let Ok(texels) = tex.texels() else {
                println!("{name}: no texels");
                continue;
            };
            let (mut w, mut h) = (tex.width as usize, tex.height as usize);
            let mut levels: Vec<Vec<u8>> =
                vec![texels.as_chunks::<4>().0.iter().map(|p| p[3]).collect()];
            while w > 1 && h > 1 {
                let prev = levels.last().unwrap();
                let (nw, nh) = (w / 2, h / 2);
                let mut next = vec![0u8; nw * nh];
                for y in 0..nh {
                    for x in 0..nw {
                        let mut sum = 0u32;
                        for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                            sum += u32::from(prev[(y * 2 + dy) * w + x * 2 + dx]);
                        }
                        next[y * nw + x] = (sum / 4) as u8;
                    }
                }
                levels.push(next);
                w = nw;
                h = nh;
            }
            println!("{name} ({}x{}):", tex.width, tex.height);
            for (level, alpha) in levels.iter().enumerate() {
                let mean =
                    alpha.iter().map(|&a| f32::from(a)).sum::<f32>() / alpha.len().max(1) as f32;
                let kept = alpha.iter().filter(|&&a| f32::from(a) > 127.5).count();
                println!(
                    "  mip {level} {}x{}  mean alpha {mean:.0}  keeps {:.0}%",
                    (tex.width as usize >> level).max(1),
                    (tex.height as usize >> level).max(1),
                    kept as f32 / alpha.len().max(1) as f32 * 100.0
                );
            }
        }
        return;
    }
    // `--rows FILTER`: the library rows whose mesh list contains FILTER, with the whole list.
    if let Some(at) = args.iter().position(|a| a == "--rows") {
        let filter = args.get(at + 1).cloned().unwrap_or_default();
        let library = sf_render::objects::ObjectLibrary::load(&art);
        for (id, object) in library.object_rows() {
            if !object.meshes.iter().any(|m| m.contains(&filter)) {
                continue;
            }
            println!("object {id:#06x}: {:?}", object.meshes);
        }
        return;
    }
    for name in &args {
        let Some(bytes) = art.read(&format!("mesh/{name}.msb")) else {
            println!("{name}: not found");
            continue;
        };
        let doc = MsbDocument::parse(&bytes).unwrap();
        let (mesh, _) = Mesh::from_msb(&doc, name.clone(), None);
        println!(
            "{name}: {} submeshes, {} vertices, {} indices",
            mesh.submeshes.len(),
            mesh.vertices.len(),
            mesh.indices.len()
        );
        for (s, range) in mesh.submeshes.iter().enumerate() {
            let block = doc.submeshes.get(s);
            let mode = block
                .and_then(|b| b.material_raw.get(0x0A).copied())
                .unwrap_or(0);
            let op = block
                .and_then(|b| b.material_raw.get(0x0B).copied())
                .unwrap_or(255);
            let flags = block
                .and_then(|b| b.material_raw.get(0x0C).copied())
                .unwrap_or(0);
            let bias = block
                .and_then(|b| b.material_raw.get(0x0D).copied())
                .unwrap_or(0);
            let texture = block
                .and_then(|b| b.material_texture_name())
                .unwrap_or_else(|| "-".to_string());
            let material = block
                .and_then(|b| b.material_name())
                .unwrap_or_else(|| "-".to_string());
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            let mut n = 0usize;
            let idx = mesh
                .indices
                .get(range.first_index..range.first_index + range.index_count)
                .unwrap_or(&[]);
            for &i in idx {
                let Some(v) = mesh.vertices.get(i as usize) else {
                    continue;
                };
                for k in 0..3 {
                    lo[k] = lo[k].min(v.position[k]);
                    hi[k] = hi[k].max(v.position[k]);
                }
                n += 1;
            }
            println!(
                "  [{s}] tris {:>4} verts {n:>4}  mode {mode} op {op:>3} flags {flags:#04x} bias {bias}  \
                 x {:.2}..{:.2} y {:.2}..{:.2} z {:.2}..{:.2}  tex {texture:?} mat {material:?}",
                range.index_count / 3,
                lo[0],
                hi[0],
                lo[1],
                hi[1],
                lo[2],
                hi[2],
            );
            let self_illum = block.map(|b| {
                [
                    b.material_raw.get(0xA6).copied().unwrap_or(0),
                    b.material_raw.get(0xA7).copied().unwrap_or(0),
                    b.material_raw.get(0xA8).copied().unwrap_or(0),
                ]
            });
            if let Some([r, g, b]) = self_illum {
                if r != 0 || g != 0 || b != 0 {
                    println!("        self-illum word 0xA6..A8 = {r} {g} {b}");
                }
            }
        }
    }
}
