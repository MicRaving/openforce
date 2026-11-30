// SPDX-License-Identifier: GPL-3.0-or-later
//! Measures the cooked mesh (`.ofm`, ASSETS-03-17) against the `.glb` set it is cooked from: sizes,
//! parse times and the largest position, normal and weight error after quantisation. Reads a
//! `models_hd/` folder and writes nothing. A tool, not a gate:
//! `cooked_mesh_measure <models_hd folder>`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::time::{Duration, Instant};

use sf_render::cooked_mesh::{read_ofm, write_ofm};

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("models_hd folder"));
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "glb"))
        .collect();
    paths.sort();
    let (mut glb_bytes, mut ofm_bytes) = (0u64, 0u64);
    let (mut glb_time, mut ofm_time) = (Duration::ZERO, Duration::ZERO);
    let (mut pos_err, mut nrm_err, mut w_err) = (0f32, 0f32, 0f32);
    let mut worst = String::new();
    let mut n = 0usize;
    for p in &paths {
        let bytes = std::fs::read(p).unwrap();
        let t = Instant::now();
        let Ok(glb) = sf_assets::gltf::read_glb(&bytes) else {
            continue;
        };
        glb_time += t.elapsed();
        let cooked = write_ofm(&glb);
        let t = Instant::now();
        let back = read_ofm(&cooked).unwrap();
        ofm_time += t.elapsed();
        glb_bytes += bytes.len() as u64;
        ofm_bytes += cooked.len() as u64;
        n += 1;
        assert_eq!(back.bounds, glb.bounds);
        assert_eq!(back.bones, glb.bones);
        for (a, b) in glb.submeshes.iter().zip(&back.submeshes) {
            assert_eq!(a.indices, b.indices);
            assert_eq!(a.texture, b.texture);
            for (u, v) in a.vertices.iter().zip(&b.vertices) {
                for k in 0..3 {
                    let e = (u.position[k] - v.position[k]).abs();
                    if e > pos_err {
                        pos_err = e;
                        worst = p.display().to_string();
                    }
                    nrm_err = nrm_err.max((u.normal[k] - v.normal[k]).abs());
                }
                assert_eq!(u.uv, v.uv);
            }
            if let (Some(s), Some(t)) = (&a.skin, &b.skin) {
                for (x, y) in s.iter().zip(t) {
                    assert_eq!(x.bone, y.bone);
                    let total: f32 = x.weight.iter().sum();
                    for k in 0..4 {
                        let want = if total > 0.0 {
                            x.weight[k] / total
                        } else {
                            0.0
                        };
                        w_err = w_err.max((want - y.weight[k]).abs());
                    }
                }
            }
        }
    }
    println!(
        "{n} models: glb {:.1} MiB parse {:.0} ms; ofm {:.1} MiB parse {:.0} ms (size x{:.2}, parse x{:.2})",
        glb_bytes as f64 / 1_048_576.0,
        glb_time.as_secs_f64() * 1000.0,
        ofm_bytes as f64 / 1_048_576.0,
        ofm_time.as_secs_f64() * 1000.0,
        ofm_bytes as f64 / glb_bytes.max(1) as f64,
        ofm_time.as_secs_f64() / glb_time.as_secs_f64().max(1e-9),
    );
    println!("max error: position {pos_err:.6} ({worst}), normal {nrm_err:.5}, weight {w_err:.5}");
}
