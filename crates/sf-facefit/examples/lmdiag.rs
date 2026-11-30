// SPDX-License-Identifier: GPL-3.0-or-later
//! Landmark diagnosis (FACE-02-21): `lmdiag <out_dir> <stem>...` with `SPELLFORCE_CORPUS` set.
//! Per head it fits the template (the fit alone, no insert) and prints one line: the landmark
//! RMS and, for the mouth and chin landmarks, where the fitted template point lies against the
//! rig's target along the face's up and forward axes (head widths; + = above / in front). With
//! `PICS=1` it writes `<stem>_landmarks.png`: the host front and side with the rig's targets
//! (red) and the fitted template points (yellow). A tool, not a gate; it writes game-derived
//! pictures, so point it under `target\`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;

use sf_face::plot::Canvas;
use sf_face::preview::View;
use sf_face::v3::{self, V3};
use sf_facefit::fit::{self, FitOptions};
use sf_facefit::host::{self, Host};
use sf_facefit::ict::{Template, EXPRESSIONS};
use sf_facefit::insert::{eye_axes, host_parts};
use sf_facefit::render::{self, blit};

const BG: [u8; 4] = [24, 26, 30, 255];

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    let stems: Vec<String> = args.collect();
    let template = Template::load(&host::ict_dir(), &EXPRESSIONS).expect("template");
    let pics = std::env::var_os("PICS").is_some();
    {
        // The template's mouth-to-chin proportions (ICT axes, cm, y up).
        use sf_facefit::ict::{LANDMARK_68, NARROW_VERTICES};
        let x = template.neutral();
        let lm = |i: usize| x[LANDMARK_68[i] as usize];
        let (lip, menton) = (lm(57)[1], lm(8)[1]);
        let chin = (0..NARROW_VERTICES)
            .filter(|v| x[*v][0].abs() < 0.3 && x[*v][1] < lip && x[*v][1] > menton)
            .max_by(|a, b| x[*a][2].total_cmp(&x[*b][2]))
            .unwrap();
        let line = 0.5 * (lm(62)[1] + lm(66)[1]);
        let sulcus = (0..NARROW_VERTICES)
            .filter(|v| x[*v][0].abs() < 0.3 && x[*v][1] < lip && x[*v][1] > x[chin][1])
            .min_by(|a, b| x[*a][2].total_cmp(&x[*b][2]))
            .unwrap_or(chin);
        // The midline profile from the lip down, every 0.25 cm: the most forward z per band.
        let mut prof = String::new();
        let mut y = lip;
        while y > menton - 0.5 {
            let z = (0..NARROW_VERTICES)
                .filter(|v| x[*v][0].abs() < 0.3 && (x[*v][1] - y).abs() < 0.125)
                .map(|v| x[v][2])
                .fold(f32::MIN, f32::max);
            prof.push_str(&format!(" {y:.1}:{z:.2}"));
            y -= 0.25;
        }
        println!("template profile (y:z):{prof}");
        if let Some(c) = fit::template_chin(x) {
            let p = x[c as usize];
            println!(
                "template chin (FACE-02-21): vertex {c} y {:.2} z {:.2}; fraction of sulcus->menton = see spec",
                p[1], p[2]
            );
        }
        let eye_span = (lm(36)[0] - lm(45)[0]).abs();
        println!(
            "template: line {line:.2} upper-edge {:.2} lower-edge {:.2} sulcus {:.2} chin {:.2} menton {menton:.2} (y, cm); chin depth {:.2} sulcus depth {:.2} menton depth {:.2}; eye corners span {eye_span:.2}",
            lm(51)[1],
            lip,
            x[sulcus][1],
            x[chin][1],
            x[chin][2],
            x[sulcus][2],
            lm(8)[2]
        );
    }
    for stem in &stems {
        let loaded = match host::hd_dir() {
            Some(dir) => Host::load_hd(&corpus, stem, &dir).or_else(|_| Host::load(&corpus, stem)),
            None => Host::load(&corpus, stem),
        };
        let host = match loaded {
            Ok(h) => h,
            Err(e) => {
                println!("{stem}\terror {e}");
                continue;
            }
        };
        let f = fit::fit(&template, &host, &FitOptions::default());
        let hw = host.rig.head_width.max(1e-6);
        let (up, _) = eye_axes(&host);
        let fwd = v3::normalize(host.rig.frame.forward);
        let fitted = |l: &fit::Landmark| -> V3 {
            let mut m = [0.0f32; 3];
            for i in &l.ict {
                m = v3::add(m, f.positions[*i as usize]);
            }
            v3::scale(m, 1.0 / l.ict.len().max(1) as f32)
        };
        let mut line = format!(
            "{stem}\t{:.4}\t{}",
            f.residuals.landmark_rms,
            host.rig_repair.label()
        );
        for l in &f.landmarks {
            let d = v3::sub(fitted(l), l.target);
            line.push_str(&format!(
                "\t{} {:+.3}/{:+.3}",
                l.name,
                v3::dot(d, up) / hw,
                v3::dot(d, fwd) / hw
            ));
        }
        // The rig's own proportions: chin and lips below/above the mouth line.
        let rl = &host.rig.landmarks;
        let below = |p: V3| v3::dot(v3::sub(rl.mouth_centre.pos, p), up) / hw;
        line.push_str(&format!(
            "\trig chin {:.3} lower {:.3} upper {:.3}",
            below(rl.chin.pos),
            below(rl.lower_lip.pos),
            -below(rl.upper_lip.pos)
        ));
        println!("{line}");
        if pics {
            let mut c = Canvas::new(1000, 520, BG);
            let side = azimuth_towards(eye_axes(&host).1);
            let front = azimuth_towards(fwd);
            for (k, az) in [front, side].iter().enumerate() {
                let v = View {
                    azimuth_deg: *az,
                    centre: v3::lerp(rl.mouth_centre.pos, rl.nose_tip.pos, 0.3),
                    half_extent: 0.42 * hw,
                };
                let parts = host_parts(&host.smooth, host.texture.as_ref(), None, None);
                let mut pic = render::render_parts(&parts, v, 500, 2, BG);
                for l in &f.landmarks {
                    let q = v.project(l.target, 500);
                    pic.dot(q[0], q[1], 4, [255, 40, 40, 255]);
                    let q = v.project(fitted(l), 500);
                    pic.dot(q[0], q[1], 3, [255, 230, 0, 255]);
                }
                blit(&mut c, &pic, k as i32 * 500, 20);
            }
            c.text(
                4,
                4,
                1,
                &format!("{stem}  rms {:.4}", f.residuals.landmark_rms),
                [255, 255, 255, 255],
            );
            std::fs::write(
                out.join(format!("{stem}_landmarks.png")),
                c.to_png().unwrap(),
            )
            .unwrap();
        }
    }
}

/// The azimuth whose camera looks at the face from `dir` (View's camera sits at (-sin a, -cos a)).
fn azimuth_towards(dir: V3) -> f32 {
    (-dir[0]).atan2(-dir[1]).to_degrees()
}
