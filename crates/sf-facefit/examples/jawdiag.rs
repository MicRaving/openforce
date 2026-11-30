// SPDX-License-Identifier: GPL-3.0-or-later
//! Jaw fold diagnosis (FACE-02-22): `jawdiag <stem>...` with `SPELLFORCE_CORPUS` set. Per head
//! it fits the template (the fit alone, no insert) and walks every narrow vertex `jawOpen`
//! moves along its path (tenths), measuring the Jacobian determinant of the proportion field,
//! of the rim map (snap and fine snap) and of the whole fit there. It prints the smallest of
//! each and how many vertices go under 0.25 and under 0, by ring from the outer border. A tool,
//! not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::needless_range_loop
)]

use std::collections::BTreeMap;

use sf_face::v3;
use sf_facefit::field::{det, mul_m, mul_v};
use sf_facefit::fit::{self, FitOptions};
use sf_facefit::host::{self, Host};
use sf_facefit::ict::{Template, EXPRESSIONS, NARROW_VERTICES};

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let stems: Vec<String> = std::env::args().skip(1).collect();
    let template = Template::load(&host::ict_dir(), &EXPRESSIONS).expect("template");
    let shape = template.shapes.get("jawOpen").expect("jawOpen").clone();
    for stem in &stems {
        let host = match host::hd_dir() {
            Some(dir) => Host::load_hd(&corpus, stem, &dir).or_else(|_| Host::load(&corpus, stem)),
            None => Host::load(&corpus, stem),
        };
        let Ok(host) = host else {
            println!("{stem}: no host");
            continue;
        };
        if std::env::var_os("RIG").is_some() {
            // The rig's eyes, and each mirrored across the midline plane (through the nose tip
            // and the mouth, square to the face's side axis): a landmark override's numbers.
            let l = &host.rig.landmarks;
            let (_, side) = sf_facefit::insert::eye_axes(&host);
            let mid = v3::scale(v3::add(l.nose_tip.pos, l.mouth_centre.pos), 0.5);
            let mirror = |p: [f32; 3]| {
                let d = v3::dot(v3::sub(p, mid), side);
                v3::sub(p, v3::scale(side, 2.0 * d))
            };
            let hw = host.rig.head_width;
            let grid =
                sf_facefit::surface::TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
            let (up, _) = sf_facefit::insert::eye_axes(&host);
            let fwd = v3::normalize(host.rig.frame.forward);
            // Heights along the face's up axis from the nose tip, head widths (FACE-02-24).
            let h = |p: [f32; 3]| v3::dot(v3::sub(p, l.nose_tip.pos), up) / hw;
            println!(
                "{stem}: heights eyes {:+.3} {:+.3} mouth {:+.3} chin {:+.3}",
                h(l.eye_left.pos),
                h(l.eye_right.pos),
                h(l.mouth_centre.pos),
                h(l.chin.pos)
            );
            // `EYE_<NAME>=s,u`: a guess s, u head widths along the side and up axes from the
            // rig's eye, put on the surface and refined by the painted-eye search.
            for (name, p) in [("eye_left", l.eye_left.pos), ("eye_right", l.eye_right.pos)] {
                println!(
                    "{stem}: {name} {p:?} side {:+.3} hw; mirrored {:?}",
                    v3::dot(v3::sub(p, mid), side) / hw,
                    mirror(p)
                );
                let key = format!("EYE_{}", name.to_uppercase());
                if let Ok(off) = std::env::var(&key) {
                    let v: Vec<f32> = off
                        .split(',')
                        .filter_map(|x| x.trim().parse().ok())
                        .collect();
                    if let [s, u] = v[..] {
                        let g = v3::add(p, v3::add(v3::scale(side, s * hw), v3::scale(up, u * hw)));
                        let g = grid.ray(g, fwd, 0.3 * hw).map_or(g, |h| h.point);
                        let e = sf_facefit::features::refine_eye(&host, &grid, g);
                        println!(
                            "  guess {g:?}; painted eye {:?}",
                            e.map(|e| (e.position, e.confidence))
                        );
                    }
                }
            }
            continue;
        }
        let f = fit::fit(&template, &host, &FitOptions::default());
        let (mut wf, mut wr, mut wt) = (f32::MAX, f32::MAX, f32::MAX);
        let mut by: BTreeMap<u32, [usize; 4]> = BTreeMap::new();
        let (mut coarse, mut fine) = (f32::MAX, f32::MAX);
        for v in 0..NARROW_VERTICES.min(shape.len()) {
            let d = shape[v];
            if v3::len(d) < 0.1 {
                continue;
            }
            let y0 = f.identity[v];
            let step = v3::scale(mul_v(&f.rotation, d), f.scale);
            let (mut vf, mut vr, mut vt) = (f32::MAX, f32::MAX, f32::MAX);
            for k in 0..=10 {
                let y = v3::add(y0, v3::scale(step, k as f32 / 10.0));
                let jf = f.field.jacobian(y);
                let z = v3::add(y, f.field.at(y));
                let jr = f.rim_jacobian(z);
                coarse = coarse.min(det(&f.rim.jacobian(z)));
                fine = fine.min(det(&f.rim_fine.jacobian(z)));
                vf = vf.min(det(&jf));
                vr = vr.min(det(&jr));
                vt = vt.min(det(&mul_m(&jr, &jf)));
            }
            wf = wf.min(vf);
            wr = wr.min(vr);
            wt = wt.min(vt);
            let ring = f.rings[v].min(12);
            let e = by.entry(ring).or_default();
            e[0] += usize::from(vr < 0.25);
            e[1] += usize::from(vr < 0.0);
            e[2] += usize::from(vf < 0.25);
            e[3] += usize::from(vt < 0.25);
        }
        println!(
            "{stem}: min det field {wf:.3} rim {wr:.3} (snap {coarse:.3} fine {fine:.3}) whole {wt:.3}; snap plain {:.3}; rim gap {:.5}; rest det {:.3} -> {:.3}; band crossings (rest, jaw) {:?} -> {:?}, untangled {}",
            f.residuals.rim_fold_plain,
            f.residuals.rim_after,
            f.residuals.rim_rest_fold_plain,
            f.residuals.rim_rest_fold,
            f.residuals.band_crossings_plain,
            f.residuals.band_crossings,
            f.residuals.untangled
        );
        // The border's snap: its size against the border spacing, the largest ten, where.
        let hw = host.rig.head_width;
        let ol = &f.outer_loop;
        let spacing = (0..ol.len())
            .map(|k| {
                v3::len(v3::sub(
                    f.proportioned[ol[(k + 1) % ol.len()] as usize],
                    f.proportioned[ol[k] as usize],
                ))
            })
            .sum::<f32>()
            / ol.len().max(1) as f32;
        let (up, side) = sf_facefit::insert::eye_axes(&host);
        let fwd = v3::normalize(host.rig.frame.forward);
        let m = host.rig.landmarks.mouth_centre.pos;
        let mut snaps: Vec<(f32, u32)> = ol
            .iter()
            .map(|v| {
                let s = v3::sub(f.positions[*v as usize], f.proportioned[*v as usize]);
                (v3::len(s), *v)
            })
            .collect();
        snaps.sort_by(|a, b| b.0.total_cmp(&a.0));
        println!(
            "  border {} vertices, spacing {:.4} hw; snaps over 1 spacing {}",
            ol.len(),
            spacing / hw,
            snaps.iter().filter(|s| s.0 > spacing).count()
        );
        for (s, v) in snaps.iter().take(8) {
            let z = f.proportioned[*v as usize];
            let d = v3::sub(z, m);
            let sn = v3::sub(f.positions[*v as usize], z);
            println!(
                "    v{v}: snap {:.2} sp at side {:+.3} up {:+.3} fwd {:+.3}; snap dir up {:+.2} fwd {:+.2} side {:+.2}",
                s / spacing,
                v3::dot(d, side) / hw,
                v3::dot(d, up) / hw,
                v3::dot(d, fwd) / hw,
                v3::dot(sn, up) / s.max(1e-9),
                v3::dot(sn, fwd) / s.max(1e-9),
                v3::dot(sn, side) / s.max(1e-9),
            );
        }
        // The worst path points of the snap: where, and its gradient in face axes.
        let mut worst: Vec<(f32, usize, usize)> = Vec::new();
        for v in 0..NARROW_VERTICES.min(shape.len()) {
            let d = shape[v];
            if v3::len(d) < 0.1 {
                continue;
            }
            let step = v3::scale(mul_v(&f.rotation, d), f.scale);
            for k in 0..=10 {
                let y = v3::add(f.identity[v], v3::scale(step, k as f32 / 10.0));
                let z = v3::add(y, f.field.at(y));
                worst.push((det(&f.rim.jacobian(z)), v, k));
            }
        }
        worst.sort_by(|a, b| a.0.total_cmp(&b.0));
        let axes = [("up", up), ("fwd", fwd), ("side", side)];
        let mut seen_v = std::collections::BTreeSet::new();
        for (dv, v, k) in worst.iter().filter(|w| seen_v.insert(w.1)).take(6) {
            let step = v3::scale(mul_v(&f.rotation, shape[*v]), f.scale);
            let y = v3::add(f.identity[*v], v3::scale(step, *k as f32 / 10.0));
            let z = v3::add(y, f.field.at(y));
            let dz = v3::sub(z, m);
            let (nb, nd) = ol
                .iter()
                .map(|b| {
                    (
                        *b,
                        v3::len(v3::sub(f.proportioned[*b as usize], z)) / spacing,
                    )
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            let j = f.rim.jacobian(z);
            let mut g = String::new();
            for (na, a) in axes {
                let col = mul_v(&j, a);
                let col = v3::sub(col, a);
                g += &format!(
                    " d/d{na}=({:+.2},{:+.2},{:+.2})",
                    v3::dot(col, up),
                    v3::dot(col, fwd),
                    v3::dot(col, side)
                );
            }
            let off = f.rim.at(z);
            println!(
                "    det {dv:+.2} v{v} ring {} t {k} at up {:+.3} fwd {:+.3} side {:+.3}; nearest border v{nb} {nd:.2} sp; snap here ({:+.2},{:+.2},{:+.2}) sp; grad(u,f,s){g}",
                f.rings[*v],
                v3::dot(dz, up) / hw,
                v3::dot(dz, fwd) / hw,
                v3::dot(dz, side) / hw,
                v3::dot(off, up) / spacing,
                v3::dot(off, fwd) / spacing,
                v3::dot(off, side) / spacing,
            );
        }
        for (r, c) in by.iter().filter(|(_, c)| c.iter().any(|x| *x > 0)) {
            println!(
                "  ring {r:2}: rim<0.25 {:4} rim<0 {:4} field<0.25 {:4} whole<0.25 {:4}",
                c[0], c[1], c[2], c[3]
            );
        }
        // `REST=1`: the rim map's determinant at rest, at every narrow vertex of the band
        // (rings 0-9), and the worst ones with their nearest border vertex (FACE-02-25).
        if std::env::var_os("REST").is_some() {
            let mut rest: Vec<(f32, usize)> = (0..NARROW_VERTICES)
                .filter(|v| f.rings[*v] <= 9)
                .map(|v| (det(&f.rim_jacobian(f.proportioned[v])), v))
                .collect();
            rest.sort_by(|a, b| a.0.total_cmp(&b.0));
            println!(
                "  rest: rim det min {:.3}; under 0.25 {}, under 0 {}; fit rest fold {:.3}",
                rest.first().map_or(1.0, |r| r.0),
                rest.iter().filter(|r| r.0 < 0.25).count(),
                rest.iter().filter(|r| r.0 < 0.0).count(),
                f.residuals.rim_rest_fold
            );
            for (dv, v) in rest.iter().take(10) {
                let z = f.proportioned[*v];
                let dz = v3::sub(z, m);
                let (nb, nd) = ol
                    .iter()
                    .map(|b| {
                        (
                            *b,
                            v3::len(v3::sub(f.proportioned[*b as usize], z)) / spacing,
                        )
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .unwrap();
                let sn = v3::sub(f.positions[nb as usize], f.proportioned[nb as usize]);
                println!(
                    "    rest det {dv:+.2} v{v} ring {} at side {:+.3} up {:+.3} fwd {:+.3}; border v{nb} {nd:.2} sp, its snap {:.2} sp dir up {:+.2} fwd {:+.2} side {:+.2}",
                    f.rings[*v],
                    v3::dot(dz, side) / hw,
                    v3::dot(dz, up) / hw,
                    v3::dot(dz, fwd) / hw,
                    v3::len(sn) / spacing,
                    v3::dot(sn, up) / v3::len(sn).max(1e-9),
                    v3::dot(sn, fwd) / v3::len(sn).max(1e-9),
                    v3::dot(sn, side) / v3::len(sn).max(1e-9),
                );
            }
        }
    }
}
