// SPDX-License-Identifier: GPL-3.0-or-later
//! Painted-mouth diagnosis (FACE-02-31): `mouthdiag <out_dir> <stem>...` with `SPELLFORCE_CORPUS`
//! set (and `OPENFORCE_MODELS_HD` for the HD hosts). Per head it reads the painted mouth on the
//! host's paint (`mouthpaint::read`, round the rig's mouth centre) and appends one row to
//! `<out_dir>/mouth_<pid>.tsv`: stem, confident, contrast, then the rig's lip line, upper and
//! lower lip against the paint's (rig minus paint along the face's up axis, head widths; the
//! paint's lips half way from its line to each edge), the paint's edges and half-width. A tool,
//! not a gate; point it under `target\`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::io::Write;
use std::path::PathBuf;

use sf_face::v3;
use sf_facefit::host::{self, Host};
use sf_facefit::mouthpaint;
use sf_facefit::surface::TriGrid;

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    let tsv = out.join(format!("mouth_{}.tsv", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(tsv)
        .unwrap();
    for stem in args {
        let loaded = match host::hd_dir() {
            Some(dir) => {
                Host::load_hd(&corpus, &stem, &dir).or_else(|_| Host::load(&corpus, &stem))
            }
            None => Host::load(&corpus, &stem),
        };
        let host = match loaded {
            Ok(h) => h,
            Err(e) => {
                writeln!(file, "{stem}\tload error: {e}").unwrap();
                continue;
            }
        };
        let Some(image) = host.texture.as_ref() else {
            writeln!(file, "{stem}\tno texture").unwrap();
            continue;
        };
        let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
        let hw = host.rig.head_width.max(1e-6);
        let f = &host.rig.frame;
        let fwd = v3::normalize(f.forward);
        let up = v3::normalize(v3::sub(f.up, v3::scale(fwd, v3::dot(f.up, fwd))));
        let side = v3::cross(up, fwd);
        let l = &host.rig.landmarks;
        let m = l.mouth_centre.pos;
        let paint = |x: f32, y: f32| {
            let p = v3::add(v3::add(m, v3::scale(side, x * hw)), v3::scale(up, y * hw));
            let h = grid.ray_ahead(
                v3::add(p, v3::scale(fwd, 0.5 * hw)),
                v3::scale(fwd, -1.0),
                hw,
            )?;
            let uv = host.smooth.uv_at(h.triangle, h.bary);
            Some(image.sample_bilinear(uv[0], uv[1]))
        };
        let eyes = v3::len(v3::sub(l.eye_left.pos, l.eye_right.pos)) / hw;
        let rel = |p: [f32; 3]| v3::dot(v3::sub(p, m), up) / hw;
        let opt = |v: Option<f32>| v.map_or("-".to_string(), |v| format!("{v:.4}"));
        match mouthpaint::read(paint, eyes) {
            Some(mp) => {
                let lips = mp.lips();
                writeln!(
                    file,
                    "{stem}\t{}\t{:.3}\t{:.4}\t{}\t{}\t{}\t{}\t{}",
                    mp.confident,
                    mp.contrast,
                    -mp.line,
                    opt(lips.map(|p| rel(l.upper_lip.pos) - p.0)),
                    opt(lips.map(|p| rel(l.lower_lip.pos) - p.1)),
                    opt(mp.upper),
                    opt(mp.lower),
                    opt(mp.half_width),
                )
                .unwrap();
            }
            None => writeln!(file, "{stem}\tno read").unwrap(),
        }
    }
}
