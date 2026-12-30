// SPDX-License-Identifier: GPL-3.0-or-later
//! Painted-mouth override suggestion (lane facefit70, ours): `mouthfind <stem>...` with
//! `SPELLFORCE_CORPUS` set. Per head it reads the painted mouth round the rig's mouth centre
//! (`mouthpaint::read`) and prints the mouth landmarks shifted along the face's up axis so the
//! rig's lip line sits on the paint's, each projected back onto the shipped surface, as an
//! `overrides.json` fragment. `LIKE=<other stem>` prints that head's mouth landmarks carried over
//! by texture position instead (two heads on one texture). A diagnostic tool; point any output under `target\`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::v3;
use sf_facefit::host::{self, Host};
use sf_facefit::mouthpaint;
use sf_facefit::surface::TriGrid;

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    for stem in std::env::args().skip(1) {
        let host = match Host::load(&corpus, &stem) {
            Ok(h) => h,
            Err(e) => {
                println!("{stem}: no host: {e}");
                continue;
            }
        };
        if let Ok(other) = std::env::var("LIKE") {
            like(&host, &Host::load(&corpus, &other).expect("LIKE"));
            continue;
        }
        let Some(image) = host.texture.as_ref() else {
            println!("{stem}: no texture");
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
        let Some(mp) = mouthpaint::read(paint, eyes) else {
            println!("{stem}: no painted-mouth read");
            continue;
        };
        let rel = |p: [f32; 3]| v3::dot(v3::sub(p, m), up) / hw;
        // The rig's lip line sits half way between its lip landmarks; the paint's line is
        // `mp.line` up from the mouth centre. Shift every mouth landmark by the difference.
        let rig_line = 0.5 * (rel(l.upper_lip.pos) + rel(l.lower_lip.pos));
        // `FORCE_SHIFT_HW` (lane facefit70): try a shift the paint read does not suggest, to
        // judge the sheet at that placement.
        let shift = std::env::var("FORCE_SHIFT_HW")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(mp.line - rig_line);
        println!(
            "{stem}: confident {} line_found {} contrast {:.3} paint_line {:+.4} rig_line {:+.4} shift {:+.4} hw ({:+.1} mm) edges {:?}/{:?} half_width {:?}",
            mp.confident,
            mp.line_found,
            mp.contrast,
            mp.line,
            rig_line,
            shift,
            shift * hw * 1000.0,
            mp.upper,
            mp.lower,
            mp.half_width
        );
        let forced = std::env::var_os("FORCE_SHIFT_HW").is_some();
        if !forced && (!mp.line_found || shift.abs() < 0.002) {
            continue;
        }
        let shifted = |name: &str, p: [f32; 3]| {
            let q = v3::add(p, v3::scale(up, shift * hw));
            let Some(h) = grid.ray(q, fwd, 0.3 * hw) else {
                println!("    \"{name}\": no surface");
                return;
            };
            let uv = host.fit.uv_at(h.triangle, h.bary);
            println!(
                "    \"{name}\": {{\"pos\": [{:.5}, {:.5}, {:.5}], \"uv\": [{:.5}, {:.5}]}}",
                h.point[0], h.point[1], h.point[2], uv[0], uv[1]
            );
        };
        println!("  \"landmarks\": {{");
        shifted("mouth_centre", l.mouth_centre.pos);
        shifted("upper_lip", l.upper_lip.pos);
        shifted("lower_lip", l.lower_lip.pos);
        shifted("mouth_left", l.mouth_left.pos);
        shifted("mouth_right", l.mouth_right.pos);
        shifted("chin", l.chin.pos);
        println!("  }}");
    }
}

/// `from`'s mouth and chin landmarks, at the places of `to` that wear the same texels.
fn like(to: &Host, from: &Host) {
    let grid = TriGrid::new(&from.fit.positions, &from.fit.triangles);
    let fwd = v3::normalize(from.rig.frame.forward);
    let l = &from.rig.landmarks;
    for (name, lm) in [
        ("mouth_centre", &l.mouth_centre),
        ("upper_lip", &l.upper_lip),
        ("lower_lip", &l.lower_lip),
        ("mouth_left", &l.mouth_left),
        ("mouth_right", &l.mouth_right),
        ("chin", &l.chin),
    ] {
        let Some(h) = grid.ray(lm.pos, fwd, 0.3 * from.rig.head_width) else {
            println!("    \"{name}\": no surface");
            continue;
        };
        let uv = from.fit.uv_at(h.triangle, h.bary);
        let s = &to.fit;
        // The triangle that wears `uv`, or comes nearest to it.
        let best = (0..s.triangles.len())
            .map(|t| {
                let [a, b, c] =
                    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|w| s.uv_at(t, w));
                let d = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
                let v = ((uv[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (uv[1] - a[1])) / d;
                let w = ((b[0] - a[0]) * (uv[1] - a[1]) - (uv[0] - a[0]) * (b[1] - a[1])) / d;
                let bary = [1.0 - v - w, v, w];
                (bary.into_iter().fold(f32::INFINITY, f32::min), t, bary)
            })
            .filter(|(least, ..)| least.is_finite())
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let Some((least, t, w)) = best else {
            continue;
        };
        let tri = s.triangles[t].map(|i| s.positions[i as usize]);
        let p = [0, 1, 2].map(|k| (0..3).map(|j| w[j] * tri[j][k]).sum::<f32>());
        println!(
            "    \"{name}\": {{\"pos\": [{:.5}, {:.5}, {:.5}], \"uv\": [{:.5}, {:.5}]}}  inside {least:.3}",
            p[0], p[1], p[2], uv[0], uv[1]
        );
    }
}
