// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the template's border lies against the host (FACE-02-33): `dwarfdiag <stem>...` with
//! `SPELLFORCE_CORPUS` set. Per head it fits the template and, for each outer-border vertex
//! before the rim snap, prints how far the face surface is (in border spacings) and how far the
//! head's other submeshes are (beard, cap, hair), with its place over the mouth (side, up,
//! forward in head widths). A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::v3;
use sf_facefit::fit::{self, FitOptions};
use sf_facefit::host::{self, Host};
use sf_facefit::ict::{Template, EXPRESSIONS};
use sf_facefit::surface::TriGrid;

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let stems: Vec<String> = std::env::args().skip(1).collect();
    let template = Template::load(&host::ict_dir(), &EXPRESSIONS).expect("template");
    for stem in &stems {
        let host = match host::hd_dir() {
            Some(dir) => Host::load_hd(&corpus, stem, &dir).or_else(|_| Host::load(&corpus, stem)),
            None => Host::load(&corpus, stem),
        };
        let host = match host {
            Ok(h) => h,
            Err(e) => {
                println!("{stem}: {e}");
                continue;
            }
        };
        let f = fit::fit(&template, &host, &FitOptions::default());
        let hw = f.head_width;
        let frame = host.rig.frame;
        let mouth = host.rig.landmarks.mouth_centre.pos;
        let place = |p: [f32; 3]| {
            let d = v3::sub(p, mouth);
            [
                v3::dot(d, frame.right) / hw,
                v3::dot(d, frame.up) / hw,
                v3::dot(d, frame.forward) / hw,
            ]
        };
        let r = &f.residuals;
        println!(
            "FIT {stem} reach {:.1} trimmed {} border {} rim_before {:.3} rim_after {:.3} band {:?} -> {:?} rest_fold {:.2} rim_fold {:.2} lm {:.3}/{:.3}",
            r.border_reach, r.trimmed, f.outer_loop.len(), r.rim_before, r.rim_after,
            r.band_crossings_plain, r.band_crossings, r.rim_rest_fold, r.rim_fold, r.landmark_rms, r.landmark_max
        );
        if std::env::var_os("FOREHEAD").is_some() {
            // Midline-ish forehead rows: mean (up, fwd) per stage, and the host's surface depth
            // in front at that row's fitted height.
            let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
            let mid = |p: [f32; 3]| place(p);
            for row in 0..12 {
                let lo = 0.35 + 0.05 * row as f32;
                let ids: Vec<usize> = (0..sf_facefit::ict::NARROW_VERTICES)
                    .filter(|v| {
                        let q = mid(f.identity[*v]);
                        q[0].abs() < 0.12 && q[1] >= lo && q[1] < lo + 0.05
                    })
                    .collect();
                if ids.is_empty() {
                    continue;
                }
                let mean = |pts: &[[f32; 3]]| {
                    let mut s = [0.0f32; 3];
                    for v in &ids {
                        let q = mid(pts[*v]);
                        s = v3::add(s, q);
                    }
                    v3::scale(s, 1.0 / ids.len() as f32)
                };
                let (a, b, c) = (mean(&f.identity), mean(&f.proportioned), mean(&f.positions));
                // Host in front: first hit from far ahead, at the fitted point's side/up.
                let p = ids
                    .iter()
                    .fold([0.0f32; 3], |s, v| v3::add(s, f.positions[*v]));
                let p = v3::scale(p, 1.0 / ids.len() as f32);
                let fwd = v3::normalize(frame.forward);
                let start = v3::add(p, v3::scale(fwd, hw));
                let hit = grid
                    .ray(start, v3::scale(fwd, -1.0), 2.0 * hw)
                    .map(|h| mid(h.point)[2]);
                let (mut dn, mut dd, mut ahead) = (0.0f32, 0.0f32, 0usize);
                for v in &ids {
                    let z = f.proportioned[*v];
                    if let Some(h) = grid.nearest(z, f32::MAX) {
                        dn += h.distance / hw;
                        dd += v3::dot(host.smooth.normal_at(h.triangle, h.bary), fwd);
                    }
                    if grid.ray(z, fwd, 0.3 * hw).is_some() {
                        ahead += 1;
                    }
                }
                let k = ids.len() as f32;
                println!(
                    "   nearest mean {:.3} hw, its normal . forward {:+.2}, host ahead within 0.3 hw {}/{}",
                    dn / k,
                    dd / k,
                    ahead,
                    ids.len()
                );
                println!(
                    "ROW up {lo:.2} n {:3} | id up {:+.3} fwd {:+.3} | prop up {:+.3} fwd {:+.3} | fit up {:+.3} fwd {:+.3} | host front fwd {:?}",
                    ids.len(), a[1], a[2], b[1], b[2], c[1], c[2], hit.map(|x| (x * 1000.0).round() / 1000.0)
                );
            }
        }
        let l = &host.rig.landmarks;
        for (name, lm) in [
            ("nose_tip", &l.nose_tip),
            ("mouth_centre", &l.mouth_centre),
            ("upper_lip", &l.upper_lip),
            ("lower_lip", &l.lower_lip),
            ("chin", &l.chin),
        ] {
            let p = place(lm.pos);
            println!(
                "LM {name} {:?} side {:+.3} up {:+.3} fwd {:+.3}",
                lm.pos, p[0], p[1], p[2]
            );
        }
        let face = host.head.face_submesh;
        println!(
            "{stem}: face submesh {face:?}, hd {:?}",
            host.version.source
        );
        let mut others = Vec::new();
        for (s, first, count) in &host.head.submeshes {
            let range = *first..*first + *count;
            let tris: Vec<[u32; 3]> = host
                .head
                .triangles
                .iter()
                .filter(|t| t.iter().all(|v| range.contains(v)))
                .copied()
                .collect();
            let w: f32 = range
                .clone()
                .map(|v| host.head.head_weight[v as usize])
                .sum::<f32>()
                / (*count).max(1) as f32;
            println!(
                "  submesh {s}: {count} vertices, {} triangles, head weight {w:.2}",
                tris.len()
            );
            if Some(*s) != face {
                others.push((*s, TriGrid::new(&host.head.positions, &tris)));
            }
        }
        let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
        let lp = &f.outer_loop;
        let mut spacing = 0.0;
        for k in 0..lp.len() {
            spacing += v3::len(v3::sub(
                f.proportioned[lp[k] as usize],
                f.proportioned[lp[(k + 1) % lp.len()] as usize],
            ));
        }
        spacing /= lp.len().max(1) as f32;
        if std::env::var_os("SUMMARY").is_some() {
            let d: Vec<f32> = lp
                .iter()
                .map(|v| {
                    grid.nearest(f.proportioned[*v as usize], f32::MAX)
                        .map_or(0.0, |h| h.distance / spacing)
                })
                .collect();
            let max = d.iter().fold(0.0f32, |m, x| m.max(*x));
            let over = |t: f32| d.iter().filter(|x| **x > t).count();
            println!(
                "SUM {stem} max {max:.1} over3 {} over4 {} over6 {}",
                over(3.0),
                over(4.0),
                over(6.0)
            );
            continue;
        }
        println!(
            "  border {} vertices, spacing {:.4} hw",
            lp.len(),
            spacing / hw
        );
        for (k, &v) in lp.iter().enumerate() {
            if k % 4 != 0 {
                continue;
            }
            let z = f.proportioned[v as usize];
            let dface = grid
                .nearest(z, f32::MAX)
                .map_or(f32::NAN, |h| h.distance / spacing);
            let near_other = others
                .iter()
                .filter_map(|(s, g)| g.nearest(z, f32::MAX).map(|h| (h.distance / spacing, *s)))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let p = place(z);
            let after = f.positions[v as usize];
            let moved = v3::len(v3::sub(after, z)) / spacing;
            println!(
                "  v{v:5} side {:+.2} up {:+.2} fwd {:+.2} | face {:5.1} sp | other {:?} | snap {:5.1} sp",
                p[0], p[1], p[2], dface, near_other.map(|(d, s)| (format!("{d:.1}"), s)), moved
            );
        }
    }
}
