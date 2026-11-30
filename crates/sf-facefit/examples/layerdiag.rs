// SPDX-License-Identifier: GPL-3.0-or-later
//! Two host layers over the face (FACE-02-33, the stepped foreheads): `layerdiag <stem>...` with
//! `SPELLFORCE_CORPUS` set. Per head it looks along the face's forward axis from each triangle of
//! the fitted surface and prints, per height band over the eye line (head widths), how many
//! triangles have more of the face behind them (over) or in front of them (under) within
//! 0.03-0.25 head widths, and the mean paint of each against the cheeks'. A tool, not a gate.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::indexing_slicing)]

use sf_face::v3;
use sf_facefit::host::{self, Host};
use sf_facefit::surface::TriGrid;

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    for stem in std::env::args().skip(1) {
        let host = match host::hd_dir() {
            Some(dir) => {
                Host::load_hd(&corpus, &stem, &dir).or_else(|_| Host::load(&corpus, &stem))
            }
            None => Host::load(&corpus, &stem),
        };
        let Ok(host) = host else {
            println!("{stem}: no host");
            continue;
        };
        if std::env::var_os("CUTCOUNT").is_some() {
            // The face submesh's region triangles the alpha test discards (FACE-02-33).
            let h = &host.head;
            let range = h
                .submeshes
                .iter()
                .find(|(s, _, _)| Some(*s) == h.face_submesh)
                .map_or(0..0, |(_, f, c)| *f..*f + *c);
            let w = |v: u32| h.head_weight.get(v as usize).copied().unwrap_or(0.0);
            let region: Vec<&[u32; 3]> = h
                .triangles
                .iter()
                .filter(|t| t.iter().all(|v| range.contains(v)))
                .filter(|t| (w(t[0]) + w(t[1]) + w(t[2])) / 3.0 >= 0.25)
                .collect();
            let cut = host.texture.as_ref().map_or(0, |img| {
                region
                    .iter()
                    .filter(|t| host::alpha_cut(img, t.map(|v| h.uvs[v as usize])))
                    .count()
            });
            println!(
                "CUT {stem} {cut} of {} (alpha-tested {})",
                region.len(),
                host.face_alpha_tested
            );
            continue;
        }
        let s = &host.smooth;
        let grid = TriGrid::new(&s.positions, &s.triangles);
        let l = &host.rig.landmarks;
        let hw = v3::len(v3::sub(l.eye_left.pos, l.eye_right.pos)) / 0.42;
        let fwd = v3::normalize(host.rig.frame.forward);
        let up = v3::normalize(host.rig.frame.up);
        let eye = v3::scale(v3::add(l.eye_left.pos, l.eye_right.pos), 0.5);
        let paint = |t: usize| {
            let uv = s.uv_at(t, [1.0 / 3.0; 3]);
            host.texture
                .as_ref()
                .map_or([0.0; 3], |i| i.sample(uv[0], uv[1]))
        };
        let centre = |t: usize| {
            let tri = s.triangles[t];
            v3::scale(
                v3::add(
                    v3::add(s.positions[tri[0] as usize], s.positions[tri[1] as usize]),
                    s.positions[tri[2] as usize],
                ),
                1.0 / 3.0,
            )
        };
        // bands of 0.1 hw from -0.6 to +0.6 over the eye line: (over n, under n, over rgb, under rgb)
        let mut bands = vec![(0usize, 0usize, [0.0f32; 3], [0.0f32; 3]); 12];
        let mut gaps: Vec<f32> = Vec::new();
        for t in 0..s.triangles.len() {
            let c = centre(t);
            if v3::dot(s.face_normal(t), fwd) < 0.3 {
                continue;
            }
            let h = v3::dot(v3::sub(c, eye), up) / hw;
            let b = ((h + 0.6) / 0.1).floor();
            if !(0.0..12.0).contains(&b) {
                continue;
            }
            let b = b as usize;
            let look = |dir: V3| {
                grid.ray_ahead(v3::add(c, v3::scale(dir, 0.03 * hw)), dir, 0.22 * hw)
                    .filter(|x| x.triangle != t && v3::dot(s.face_normal(x.triangle), fwd) > 0.3)
            };
            let p = paint(t);
            let alpha = {
                let uv = s.uv_at(t, [1.0 / 3.0; 3]);
                host.texture.as_ref().map_or(1.0, |i| i.alpha(uv[0], uv[1]))
            };
            if std::env::var_os("ALPHA").is_some() && look(v3::scale(fwd, -1.0)).is_some() {
                println!("  over t{t} up {h:+.2} alpha {alpha:.2} paint {p:.2?}");
            }
            if let Some(x) = look(v3::scale(fwd, -1.0)) {
                bands[b].0 += 1;
                bands[b].2 = v3::add(bands[b].2, p);
                gaps.push(x.distance / hw + 0.03);
            }
            if look(fwd).is_some() {
                bands[b].1 += 1;
                bands[b].3 = v3::add(bands[b].3, p);
            }
        }
        let cheek = {
            let mut acc = [0.0f32; 3];
            let mut n = 0.0f32;
            for p in [l.eye_left.pos, l.eye_right.pos] {
                let q = v3::sub(p, v3::scale(up, 0.25 * hw));
                if let Some(h) = grid.nearest(q, f32::MAX) {
                    let uv = s.uv_at(h.triangle, h.bary);
                    if let Some(i) = host.texture.as_ref() {
                        acc = v3::add(acc, i.sample(uv[0], uv[1]));
                        n += 1.0;
                    }
                }
            }
            v3::scale(acc, 1.0 / n.max(1.0))
        };
        gaps.sort_by(f32::total_cmp);
        let med = gaps.get(gaps.len() / 2).copied().unwrap_or(0.0);
        println!(
            "{stem}: {} triangles, cheek paint {:.2?}, over-gap median {med:.3} hw",
            s.triangles.len(),
            cheek
        );
        for (k, (o, u, po, pu)) in bands.iter().enumerate() {
            if *o + *u == 0 {
                continue;
            }
            let mean = |a: [f32; 3], n: usize| v3::scale(a, 1.0 / (n.max(1) as f32));
            println!(
                "  up {:+.1}..{:+.1}: over {o:4} {:.2?}  under {u:4} {:.2?}",
                -0.6 + 0.1 * k as f32,
                -0.5 + 0.1 * k as f32,
                mean(*po, *o),
                mean(*pu, *u)
            );
        }
    }
}

type V3 = [f32; 3];
