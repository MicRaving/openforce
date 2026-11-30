// SPDX-License-Identifier: GPL-3.0-or-later
//! The painted-eye search from moved guesses (FACE-02-32): `eyefind <stem> <eye> <s,u>...`
//! (`eye` is `left` or `right`; `s`, `u` in head widths along the face's side and up axes from
//! the rig's eye). Prints each find in bind space with its confidence and its offset from the
//! rig's eye, to measure an eye override on the paint. SPELLFORCE_CORPUS, OPENFORCE_MODELS_HD.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::v3;
use sf_facefit::features::refine_eye;
use sf_facefit::host::{self, Host};
use sf_facefit::surface::TriGrid;

fn main() {
    let mut args = std::env::args().skip(1);
    let stem = args.next().expect("stem");
    let which = args.next().expect("left|right");
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let host = match host::hd_dir() {
        Some(dir) => Host::load_hd(&corpus, &stem, &dir).or_else(|_| Host::load(&corpus, &stem)),
        None => Host::load(&corpus, &stem),
    }
    .expect("host");
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let hw = host.rig.head_width;
    let f = &host.rig.frame;
    let fwd = v3::normalize(f.forward);
    let up = v3::normalize(v3::sub(f.up, v3::scale(fwd, v3::dot(f.up, fwd))));
    let side = v3::cross(up, fwd);
    let l = &host.rig.landmarks;
    let rig = if which == "left" {
        l.eye_left.pos
    } else {
        l.eye_right.pos
    };
    println!("{stem} {which}: rig eye {rig:?}, head width {hw:.4}");
    for su in args {
        let (s, u) = su.split_once(',').expect("s,u");
        let (s, u): (f32, f32) = (s.parse().unwrap(), u.parse().unwrap());
        let guess = v3::add(v3::add(rig, v3::scale(side, s * hw)), v3::scale(up, u * hw));
        match refine_eye(&host, &grid, guess) {
            Some(e) => {
                let d = v3::sub(e.position, rig);
                println!(
                    "  guess {s:+.2},{u:+.2}: find [{:.4}, {:.4}, {:.4}] confidence {:.1}, from the rig side {:+.3} up {:+.3} hw",
                    e.position[0],
                    e.position[1],
                    e.position[2],
                    e.confidence,
                    v3::dot(d, side) / hw,
                    v3::dot(d, up) / hw
                );
            }
            None => println!("  guess {s:+.2},{u:+.2}: no find"),
        }
    }
}
