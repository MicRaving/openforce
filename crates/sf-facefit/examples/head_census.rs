// SPDX-License-Identifier: GPL-3.0-or-later
//! Census of every shipped head asset (lane facefit65, ours): `head_census <gamedata> [out.csv]
//! [stem...]` with `SPELLFORCE_CORPUS` set. For each head in the game folder's `faces/heads/`
//! (or the named ones) it measures the modelled eyes and mouth against the paint on the shipped
//! face and the face skin against the shipped surface, before and after FACE-02-45's rest fit
//! ([`sf_facefit::census`]), prints one line per head and writes the table as CSV.
//! Game-derived paths only: point `out.csv` under `target\`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;

use sf_face::head_asset::read_glb;
use sf_face::library::{face_sources, read_face_file};
use sf_face::v3;
use sf_facefit::census::{self, HeadMeasure};
use sf_facefit::host::{self, Host};
use sf_facefit::surface::TriGrid;

/// `HEAD_CENSUS_SUGGEST=1`: print an override JSON for a flagged head, placing both eyes on one
/// height - the mean height of the irises the paint classifier confirmed (a disc between
/// whites), else the lower find's (the find that lies level with white on both sides is the
/// eye; a find above it is the brow) - keeping each eye's own across from its best reading (the
/// iris, else the find, else the landmark), each projected onto the shipped surface for its
/// `pos` and `uv`.
fn suggest(host: &Host, m: &HeadMeasure) {
    let f = &host.rig.frame;
    let up = v3::normalize(f.up);
    let forward = v3::normalize(f.forward);
    if !m.eyes_flagged() {
        return;
    }
    let height = |p: &Option<sf_face::v3::V3>| p.map(|p| v3::dot(p, up));
    let irises: Vec<f32> = m.paint_eye.iter().filter_map(height).collect();
    let up_of = |k: usize| v3::dot(m.landmark_eye[k], up);
    let level = match irises.as_slice() {
        [] => {
            let a = m.found_eye[0].map_or(up_of(0), |p| v3::dot(p, up));
            let b = m.found_eye[1].map_or(up_of(1), |p| v3::dot(p, up));
            a.min(b)
        }
        iris => iris.iter().sum::<f32>() / iris.len() as f32,
    };
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let mut entries = Vec::new();
    for (k, name) in ["eye_left", "eye_right"].into_iter().enumerate() {
        // The classifier's iris is the paint itself; the find is only a guess at it.
        let Some(p) = m.paint_eye[k]
            .or(m.found_eye[k])
            .or(Some(m.landmark_eye[k]))
        else {
            continue;
        };
        let p = v3::add(p, v3::scale(up, level - v3::dot(p, up)));
        let Some(h) = grid.ray(p, forward, 0.05) else {
            continue;
        };
        let uv = host.fit.uv_at(h.triangle, h.bary);
        entries.push(format!(
            "    \"{name}\": {{\"pos\": [{:.5}, {:.5}, {:.5}], \"uv\": [{:.5}, {:.5}]}}",
            h.point[0], h.point[1], h.point[2], uv[0], uv[1]
        ));
    }
    if entries.is_empty() {
        return;
    }
    println!(
        "\"{}\": {{\n  \"reason\": \"facefit69: the modelled eyes were off the paint; the painted eyes placed on the classifier's iris (or the lower find)\",\n  \"landmarks\": {{\n{}\n  }}\n}}",
        host.stem,
        entries.join(",\n")
    );
}

/// A position in millimetres, for the verbose line.
fn mm(p: [f32; 3]) -> String {
    format!(
        "({:.1}, {:.1}, {:.1})",
        p[0] * 1000.0,
        p[1] * 1000.0,
        p[2] * 1000.0
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let gamedata = PathBuf::from(
        args.next()
            .expect("head_census <gamedata> [out.csv] [stem...]"),
    );
    let out = args.next().filter(|s| !s.is_empty()).map(PathBuf::from);
    let only: Vec<String> = args.collect();
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let sources = face_sources(&gamedata);
    let mut stems: Vec<String> = sources
        .names_under("faces/heads/")
        .into_iter()
        .filter_map(|n| {
            n.strip_prefix("faces/heads/")
                .and_then(|n| n.strip_suffix(".glb"))
                .map(str::to_string)
        })
        .collect();
    stems.sort();
    if !only.is_empty() {
        stems.retain(|s| only.iter().any(|o| o.eq_ignore_ascii_case(s)));
    }
    println!(
        "{} heads; eye/mouth tolerance {:.1} mm",
        stems.len(),
        census::TOLERANCE * 1000.0
    );
    let mut csv = String::from(
        "head,eye_left_mm,eye_right_mm,eye_left_source,eye_right_source,eye_left_landmark_mm,eye_right_landmark_mm,eye_left_find_mm,eye_right_find_mm,eye_left_confidence,eye_right_confidence,mouth_mm,skin_median_mm,skin_max_mm,rest_median_mm,rest_max_mm,verdict\n",
    );
    let (mut flagged, mut failed) = (0usize, 0usize);
    for stem in &stems {
        let Some(bytes) = read_face_file(&sources, &format!("heads/{stem}.glb")) else {
            println!("{stem}: no head asset");
            continue;
        };
        let asset = match read_glb(&bytes) {
            Ok(a) => a,
            Err(e) => {
                println!("{stem}: head asset refused: {e}");
                failed += 1;
                continue;
            }
        };
        let host = match Host::load(&corpus, stem) {
            Ok(h) => h,
            Err(e) => {
                println!("{stem}: no host: {e}");
                failed += 1;
                continue;
            }
        };
        let m = census::measure(&host, &asset);
        // `DUMP_DIR`: the eye samples of both eyes in `irisdump --replay`'s format, so a change
        // to the paint read is measured on every head without building an insert per head.
        if let (Some(dir), Some(pair)) = (std::env::var_os("DUMP_DIR"), &m.eye_paint) {
            let mut text = String::new();
            for e in pair {
                let skin = sf_facefit::eyepaint::local_skin(&e.samples).map_or(e.legacy, |s| s.0);
                text.push_str("eye\n");
                for c in [skin, e.legacy] {
                    text.push_str(&format!("{} {} {}\n", c[0], c[1], c[2]));
                }
                for c in &e.samples.colours {
                    match c {
                        Some(c) => text.push_str(&format!("{} {} {}\n", c[0], c[1], c[2])),
                        None => text.push_str("-\n"),
                    }
                }
            }
            let dir = PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{stem}.eyes")), text).unwrap();
        }
        let verdict = m.verdict();
        if verdict != "ok" {
            flagged += 1;
        }
        println!(
            "{stem}: eyes {:?} / {:?} (conf {:.1} / {:.1}), mouth {:?}, rest {:.2} -> {:.2} mm max: {verdict}",
            m.eye[0].map(|d| d * 1000.0),
            m.eye[1].map(|d| d * 1000.0),
            m.eye_confidence[0],
            m.eye_confidence[1],
            m.mouth.map(|d| d * 1000.0),
            m.skin_max * 1000.0,
            m.rest_max * 1000.0,
        );
        if std::env::var_os("HEAD_CENSUS_VERBOSE").is_some() {
            println!(
                "  painted eye {:?} / {:?} ({:?}, conf {:.1} / {:.1}), found {:?} / {:?}, landmark {:?} / {:?}",
                m.painted_eye[0].map(mm),
                m.painted_eye[1].map(mm),
                m.eye_source,
                m.eye_confidence[0],
                m.eye_confidence[1],
                m.found_eye[0].map(mm),
                m.found_eye[1].map(mm),
                mm(m.landmark_eye[0]),
                mm(m.landmark_eye[1]),
            );
            println!(
                "  paint iris {:?} / {:?}, whites at landmark/find {:?} / {:?}, between {:?} / {:?}",
                m.paint_eye[0].map(mm),
                m.paint_eye[1].map(mm),
                m.paint_whites[0],
                m.paint_whites[1],
                m.paint_between[0],
                m.paint_between[1],
            );
            // The eye positions in the face's own plane: across (side), up - what an override
            // moves. Each as the landmark, then the find.
            let f = &host.rig.frame;
            let of = |p: [f32; 3]| (sf_face::v3::dot(p, f.right), sf_face::v3::dot(p, f.up));
            for k in 0..2 {
                let a = of(m.landmark_eye[k]);
                let b = m.found_eye[k].map(of);
                println!(
                    "  eye {k}: landmark across {:+.2} up {:+.2} mm, find {:?} (head width {:.1} mm)",
                    a.0 * 1000.0,
                    a.1 * 1000.0,
                    b.map(|b| format!("across {:+.2} up {:+.2} mm", b.0 * 1000.0, b.1 * 1000.0)),
                    host.rig.head_width * 1000.0,
                );
            }
            println!(
                "  opening {:?} / {:?}, eyeball {:?} / {:?}; painted mouth {:?}, modelled {:?}; skin median {:.2} mm",
                m.modelled_eye[0].map(mm),
                m.modelled_eye[1].map(mm),
                m.eyeball[0].map(mm),
                m.eyeball[1].map(mm),
                m.painted_mouth.map(mm),
                m.modelled_mouth.map(mm),
                m.skin_median * 1000.0,
            );
        }
        let mm = |v: Option<f32>| v.map_or(String::from("-"), |d| format!("{:.2}", d * 1000.0));
        let row = format!(
            "{stem},{},{},{},{},{},{},{},{},{:.2},{:.2},{},{:.2},{:.2},{:.2},{:.2},{verdict}\n",
            mm(m.eye[0]),
            mm(m.eye[1]),
            m.eye_source[0],
            m.eye_source[1],
            mm(m.eye_landmark[0]),
            mm(m.eye_landmark[1]),
            mm(m.eye_find[0]),
            mm(m.eye_find[1]),
            m.eye_confidence[0],
            m.eye_confidence[1],
            mm(m.mouth),
            m.skin_median * 1000.0,
            m.skin_max * 1000.0,
            m.rest_median * 1000.0,
            m.rest_max * 1000.0,
        );
        csv.push_str(&row);
        if std::env::var_os("HEAD_CENSUS_SUGGEST").is_some() {
            suggest(&host, &m);
        }
    }
    println!(
        "{flagged} of {} heads flagged, {failed} not measured",
        stems.len()
    );
    if let Some(path) = out {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(&path, csv).unwrap();
        println!("{}", path.display());
    }
}
