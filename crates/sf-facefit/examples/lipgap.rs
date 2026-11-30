// SPDX-License-Identifier: GPL-3.0-or-later
//! What shows between the lips at rest (FACE-02-32): `lipgap <stem>...`. Rays from the front
//! camera through a grid around the lip line (across +-0.12 hw, up +-0.03 hw); per ray the first
//! insert part hit and its height over the lip line's centre. Prints, per part, how many rays
//! it takes and its height range. SPELLFORCE_CORPUS, OPENFORCE_MODELS_HD.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::collections::BTreeMap;

use sf_face::v3;
use sf_facefit::fit::FitOptions;
use sf_facefit::host::{self, Host};
use sf_facefit::ict::{Template, EXPRESSIONS};
use sf_facefit::insert::{self, eye_axes, FacePose, Paint};
use sf_facefit::surface::TriGrid;

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let template = Template::load(&host::ict_dir(), &EXPRESSIONS).expect("template");
    for stem in std::env::args().skip(1) {
        let host = match host::hd_dir() {
            Some(dir) => {
                Host::load_hd(&corpus, &stem, &dir).or_else(|_| Host::load(&corpus, &stem))
            }
            None => Host::load(&corpus, &stem),
        }
        .expect("host");
        let ins = insert::build(&template, &host, &FitOptions::default(), Paint::Texture);
        let hw = ins.fit.head_width;
        let (up, side) = eye_axes(&host);
        let fwd = ins.forward;
        // The inner lip points (68-point 61-63 over 67-65): their gap in the template (identity
        // applied, before the proportion field) and in the fit, head widths.
        let lm = sf_facefit::ict::LANDMARK_68;
        for (a, b) in [(61, 67), (62, 66), (63, 65)] {
            let (ia, ib) = (lm[a] as usize, lm[b] as usize);
            let gap = |p: &[[f32; 3]]| {
                let d = v3::sub(p[ia], p[ib]);
                (v3::dot(d, up) / hw, v3::len(d) / hw)
            };
            println!(
                "{stem}: inner lips {a}/{b}: template (up, dist) {:?}, proportioned {:?}, fitted {:?}, insert {:?}",
                gap(&ins.fit.identity),
                gap(&ins.fit.proportioned),
                gap(&ins.fit.positions),
                gap(&ins.positions)
            );
        }
        for (label, pose) in [
            ("rest", FacePose::default()),
            ("jawOpen 0.1", FacePose::one("jawOpen", 0.1)),
        ] {
            let posed = ins.posed(&pose, eye_axes(&host));
            let mut tris = Vec::new();
            let mut owner = Vec::new();
            for p in &ins.parts {
                for t in &p.triangles {
                    tris.push(*t);
                    owner.push(p.part.label());
                }
            }
            let grid = TriGrid::new(&posed, &tris);
            let m = ins.mouth;
            let mut by: BTreeMap<&str, (usize, f32, f32)> = BTreeMap::new();
            for i in -24..=24 {
                for j in -12..=12 {
                    let p = v3::add(
                        v3::add(m, v3::scale(side, i as f32 * 0.005 * hw)),
                        v3::scale(up, j as f32 * 0.0025 * hw),
                    );
                    let start = v3::add(p, v3::scale(fwd, 0.3 * hw));
                    let Some(h) = grid.ray_ahead_exact(start, v3::scale(fwd, -1.0), 0.8 * hw)
                    else {
                        continue;
                    };
                    let mut name = owner[h.triangle];
                    if name == "skin" {
                        continue;
                    }
                    // Lower teeth and gums move with the jaw; the upper ones do not.
                    let jaw = ins.shapes.get("jawOpen");
                    let moves = tris[h.triangle].iter().any(|v| {
                        jaw.and_then(|d| d.get(*v as usize))
                            .is_some_and(|d| v3::len(*d) > 0.02 * hw)
                    });
                    if name == "teeth" {
                        name = if moves { "lower teeth" } else { "upper teeth" };
                    }
                    let height = v3::dot(v3::sub(h.point, m), up) / hw;
                    let e = by.entry(name).or_insert((0, f32::MAX, f32::MIN));
                    e.0 += 1;
                    e.1 = e.1.min(height);
                    e.2 = e.2.max(height);
                }
            }
            println!("{stem} {label}: rays past the skin {by:?}");
        }
    }
}
