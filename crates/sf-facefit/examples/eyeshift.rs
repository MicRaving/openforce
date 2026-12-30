// SPDX-License-Identifier: GPL-3.0-or-later
//! An eye override moved along the face (heroface81): `eyeshift <stem> <side_mm> <up_mm>
//! <x,y,z>...` moves each point by the given millimetres along the rig frame's side and up
//! axes and projects it back onto the shipped surface along the face's forward axis, printing
//! the new `pos` and `uv` for `crates/sf-face/data/overrides.json`. SPELLFORCE_CORPUS,
//! OPENFORCE_MODELS_HD as `eyefind`. A tool, not a gate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::v3;
use sf_facefit::host::{self, Host};
use sf_facefit::surface::TriGrid;

fn main() {
    let mut args = std::env::args().skip(1);
    let stem = args.next().expect("stem");
    let side_mm: f32 = args.next().expect("side_mm").parse().unwrap();
    let up_mm: f32 = args.next().expect("up_mm").parse().unwrap();
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let host = match host::hd_dir() {
        Some(dir) => Host::load_hd(&corpus, &stem, &dir).or_else(|_| Host::load(&corpus, &stem)),
        None => Host::load(&corpus, &stem),
    }
    .expect("host");
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let f = &host.rig.frame;
    let fwd = v3::normalize(f.forward);
    let up = v3::normalize(v3::sub(f.up, v3::scale(fwd, v3::dot(f.up, fwd))));
    let side = v3::cross(up, fwd);
    for p in args {
        let c: Vec<f32> = p.split(',').map(|x| x.parse().unwrap()).collect();
        let p = [c[0], c[1], c[2]];
        let moved = v3::add(
            p,
            v3::add(
                v3::scale(side, side_mm / 1000.0),
                v3::scale(up, up_mm / 1000.0),
            ),
        );
        let origin = v3::add(moved, v3::scale(fwd, 0.03));
        match grid.ray(origin, v3::scale(fwd, -1.0), 0.08) {
            Some(h) => {
                let uv = host.smooth.uv_at(h.triangle, h.bary);
                println!(
                    "{p:?} -> pos [{:.5}, {:.5}, {:.5}] uv [{:.5}, {:.5}]",
                    h.point[0], h.point[1], h.point[2], uv[0], uv[1]
                );
            }
            None => println!("{p:?}: no surface"),
        }
    }
}
