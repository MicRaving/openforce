// SPDX-License-Identifier: GPL-3.0-or-later
//! The G0 chain on a real head (`docs/spec/FACE-02.md`, FACE-02-10): skips without the corpus
//! (`SPELLFORCE_CORPUS`) or the read-only ICT-FaceKit clone. Bounds are ours, set with margin
//! around the measured values.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_facefit::fit::FitOptions;
use sf_facefit::host::{corpus_dir, ict_dir, Host};
use sf_facefit::ict::Template;
use sf_facefit::insert::{self, Paint};

#[test]
fn the_bald_hero_fits_bakes_and_moves_within_bounds() {
    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let ict = ict_dir();
    if !ict.join("generic_neutral_mesh.obj").exists() {
        eprintln!("skip: no ICT-FaceKit at {}", ict.display());
        return;
    }
    let shapes = [
        "jawOpen",
        "mouthClose",
        "eyeBlink_L",
        "mouthSmile_R",
        "mouthPucker",
    ];
    let template = Template::load(&ict, &shapes).unwrap();
    let host = Host::load(&corpus, "figure_hero_male_head_bald").unwrap();
    let ins = insert::build(&template, &host, &FitOptions::default(), Paint::Texture);
    let s = &ins.stats;
    // The fit: landmarks within 3 % of a head width, the border on the host surface.
    assert!(
        s.fit.landmark_rms < 0.03,
        "landmark rms {}",
        s.fit.landmark_rms
    );
    assert!(s.fit.rim_after < 0.005, "rim gap {}", s.fit.rim_after);
    // The bake: nearly every texel from the host's paint - projected, or (FACE-02-30) filled
    // from projected neighbours where the host under it is no paint for it, which stays rare.
    assert!(
        (s.bake_projected + s.bake_rejected) * 10 > s.bake_covered * 9,
        "{s:?}"
    );
    assert!(s.bake_rejected * 100 < s.bake_covered * 3, "{s:?}");
    // Shapes: bounded deltas, a human jaw, nothing through the skin.
    for (name, st) in &s.shapes {
        assert!(
            st.max_delta_hw < 0.45,
            "{name} moves {} head widths",
            st.max_delta_hw
        );
    }
    assert!(
        (0.15..0.35).contains(&s.chin_travel),
        "chin {}",
        s.chin_travel
    );
    assert_eq!(s.shapes["jawOpen"].skin_crossings, 0);
    for (part, neutral, open) in &s.poke {
        assert!(
            *neutral < 0.02 && *open < 0.02,
            "{part:?} pokes {neutral} / {open}"
        );
    }
    // The stitch: a strip, and a host with its face removed.
    assert!(s.strip_triangles > 50 && s.host_removed > 100, "{s:?}");
}

/// FACE-02-12: on the HD host, the insert closes its eyes completely, its eyeballs stay inside
/// the skin at the gaze limit, the host is split as fine as the insert's rim and the hide list
/// names that host. Skips without the corpus, the template or `models_hd/<stem>.glb`.
#[test]
fn the_bald_hero_on_its_hd_host_closes_its_eyes_and_is_dense() {
    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let ict = ict_dir();
    if !ict.join("generic_neutral_mesh.obj").exists() {
        eprintln!("skip: no ICT-FaceKit at {}", ict.display());
        return;
    }
    let stem = "figure_hero_male_head_bald";
    let Some(hd) =
        sf_facefit::host::hd_dir_shard().filter(|d| d.join(format!("{stem}.glb")).exists())
    else {
        eprintln!("skip: no models_hd/{stem}.glb");
        return;
    };
    let shapes = ["jawOpen", "mouthClose", "eyeBlink_L", "eyeBlink_R"];
    let template = Template::load(&ict, &shapes).unwrap();
    let host = Host::load_hd(&corpus, stem, &hd).unwrap();
    let ins = insert::build(&template, &host, &FitOptions::default(), Paint::Texture);
    let s = &ins.stats;
    // The host version and the hide list.
    assert_eq!(ins.host_version.source, sf_facefit::host::HostSource::Hd);
    assert!(!ins.hidden_host.is_empty());
    let face = ins.host_version.face_submesh;
    let count = ins.host_version.submesh_triangles[face as usize];
    assert!(ins
        .hidden_host
        .iter()
        .all(|(sub, t)| *sub == face && *t < count));
    // Density: the insert's rim is at least as fine as the HD host there, and the split patch
    // at least as fine as the insert's rim.
    assert!(s.seam_insert_edge <= s.seam_host_edge, "{s:?}");
    assert!(
        s.seam_host_edge / s.patch_segments as f32 <= s.seam_insert_edge * 1.001,
        "{s:?}"
    );
    // The eyes: no eyeball seen through closed lids from the front or three-quarter, none
    // through the skin at the gaze limit; open eyes are seen.
    let f = host.rig.frame.forward;
    let (_, side) = insert::eye_axes(&host);
    let mut closed = insert::FacePose::default();
    closed.weights.insert("eyeBlink_L".into(), 1.0);
    closed.weights.insert("eyeBlink_R".into(), 1.0);
    for cam in sf_facefit::lids::eye_cameras(sf_face::v3::normalize(f), side) {
        let (seen, facing) = ins.eyeball_seen(&host, &closed, cam);
        assert!(
            seen <= 1,
            "{seen} of {facing} eyeball points seen through closed lids"
        );
        let (open, _) = ins.eyeball_seen(&host, &insert::FacePose::default(), cam);
        assert!(open > 200, "open eyes show only {open} points");
    }
    for e in &s.eyeball_fix {
        assert!(
            e.pierce_after <= sf_facefit::lids::PIERCE_TOLERANCE,
            "{e:?}"
        );
    }
    // G0's guards hold on the HD host too.
    assert!(s.fit.rim_after < 0.005, "rim gap {}", s.fit.rim_after);
    assert_eq!(s.shapes["jawOpen"].skin_crossings, 0);
    for (part, neutral, open) in &s.poke {
        assert!(
            *neutral < 0.02 && *open < 0.02,
            "{part:?} pokes {neutral} / {open}"
        );
    }
}

/// FACE-02-13: the lids are lid skin. The host's painted eyes are poisoned magenta in a copy
/// of its texture; built on that copy, no texel of a lid surface (lidness from 0.3) carries the
/// poison, and the closed lids - also with the gaze down, as the driver hands it over - hide the
/// eyeballs from the front and three-quarter cameras. Skips without the corpus, the template or
/// `models_hd/<stem>.glb`.
#[test]
fn lid_texels_never_take_the_painted_eye_and_closed_lids_hide_the_eyeballs() {
    use sf_face::v3;
    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let ict = ict_dir();
    if !ict.join("generic_neutral_mesh.obj").exists() {
        eprintln!("skip: no ICT-FaceKit at {}", ict.display());
        return;
    }
    let stem = "figure_hero_male_head_bald";
    let Some(hd) =
        sf_facefit::host::hd_dir_shard().filter(|d| d.join(format!("{stem}.glb")).exists())
    else {
        eprintln!("skip: no models_hd/{stem}.glb");
        return;
    };
    let shapes = [
        "eyeBlink_L",
        "eyeBlink_R",
        "eyeWide_L",
        "eyeWide_R",
        "eyeLookUp_L",
        "eyeLookUp_R",
        "eyeLookDown_L",
        "eyeLookDown_R",
    ];
    let template = Template::load(&ict, &shapes).unwrap();
    let host = Host::load_hd(&corpus, stem, &hd).unwrap();
    let first = insert::build(&template, &host, &FitOptions::default(), Paint::Texture);
    let hw = first.fit.head_width;
    let (up, side) = insert::eye_axes(&host);
    let width = first
        .stats
        .eye_regions
        .iter()
        .map(|r| r.width)
        .fold(0.0f32, f32::max)
        * hw;
    let painted: Vec<v3::V3> = first.fit.eyes.iter().map(|e| e.position).collect();
    assert_eq!(painted.len(), 2, "both painted eyes found");
    // The painted eye: an ellipse of 0.45 x 0.2 opening widths around each find (inside the
    // bake's own 1.15 x 0.55 eye radii).
    let on_eye = |p: v3::V3| {
        painted.iter().any(|c| {
            let d = v3::sub(p, *c);
            let x = v3::dot(d, side) / (0.45 * width);
            let y = v3::dot(d, up) / (0.2 * width);
            x * x + y * y < 1.0
        })
    };
    let mut poisoned = host.clone();
    let mut hits = 0usize;
    {
        let smooth = poisoned.smooth.clone();
        let tex = poisoned.texture.as_mut().unwrap();
        let n = 12;
        for (t, tri) in smooth.triangles.iter().enumerate() {
            let c = tri.map(|v| smooth.positions[v as usize]);
            let mid = v3::scale(v3::add(v3::add(c[0], c[1]), c[2]), 1.0 / 3.0);
            if painted.iter().all(|e| v3::len(v3::sub(mid, *e)) > width) {
                continue;
            }
            for i in 0..=n {
                for j in 0..=(n - i) {
                    let b = [
                        i as f32 / n as f32,
                        j as f32 / n as f32,
                        (n - i - j) as f32 / n as f32,
                    ];
                    let p = (0..3).fold([0.0; 3], |a, k| v3::add(a, v3::scale(c[k], b[k])));
                    if !on_eye(p) {
                        continue;
                    }
                    let uv = smooth.uv_at(t, b);
                    let x = (uv[0].rem_euclid(1.0) * tex.width as f32) as usize;
                    let y = (uv[1].rem_euclid(1.0) * tex.height as f32) as usize;
                    let i = (y.min(tex.height as usize - 1) * tex.width as usize
                        + x.min(tex.width as usize - 1))
                        * 4;
                    tex.rgba[i..i + 4].copy_from_slice(&[255, 0, 255, 255]);
                    hits += 1;
                }
            }
        }
    }
    assert!(
        hits > 100,
        "the painted eyes were poisoned ({hits} samples)"
    );
    let ins = insert::build(&template, &poisoned, &FitOptions::default(), Paint::Texture);
    // Every texel of a lid triangle (its corners at lidness 0.3 or more).
    let img = &ins.skin.image;
    let size = img.width as f32;
    let (mut checked, mut magenta) = (0usize, 0usize);
    for tri in &ins.parts[0].triangles {
        if tri.iter().any(|v| ins.lidness[*v as usize] < 0.3) {
            continue;
        }
        let uv = tri.map(|v| ins.uvs[v as usize]);
        let tile = [
            uv[0][0].min(uv[1][0]).min(uv[2][0]).floor(),
            uv[0][1].min(uv[1][1]).min(uv[2][1]).floor(),
        ];
        let px = uv.map(|u| [(u[0] - tile[0]) * size, (u[1] - tile[1]) * size]);
        let (a, b, c) = (px[0], px[1], px[2]);
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-9 {
            continue;
        }
        let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i32;
        let x1 = a[0].max(b[0]).max(c[0]).ceil().min(size - 1.0) as i32;
        let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i32;
        let y1 = a[1].max(b[1]).max(c[1]).ceil().min(size - 1.0) as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (qx, qy) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((b[0] - qx) * (c[1] - qy) - (b[1] - qy) * (c[0] - qx)) / area;
                let w1 = ((c[0] - qx) * (a[1] - qy) - (c[1] - qy) * (a[0] - qx)) / area;
                // Strictly inside: the edge texels belong to the neighbours too.
                if w0 < 0.05 || w1 < 0.05 || 1.0 - w0 - w1 < 0.05 {
                    continue;
                }
                let i = (y as usize * img.width as usize + x as usize) * 4;
                let [r, g, b] = [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]].map(i32::from);
                checked += 1;
                if r - g > 60 && b - g > 60 {
                    magenta += 1;
                }
            }
        }
    }
    assert!(checked > 1000, "only {checked} lid texels");
    // The poison reaches the bake where the host's paint is projected (outside the lids): the
    // check above is not empty by construction.
    let anywhere = img
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| {
            let [r, g, b] = [p[0], p[1], p[2]].map(i32::from);
            r - g > 60 && b - g > 60
        })
        .count();
    eprintln!("poisoned texels anywhere in the skin bake: {anywhere}; on lids: {magenta}");
    assert_eq!(
        magenta, 0,
        "{magenta} of {checked} lid texels carry the painted eye"
    );
    // Closed lids, straight and with the gaze down (the driver's rules: the look fades under
    // the blink, the eyes come back to straight).
    let f = v3::normalize(host.rig.frame.forward);
    let mut closed = insert::FacePose::default();
    let mut down = insert::FacePose::default();
    for s in ["_L", "_R"] {
        closed.weights.insert(format!("eyeBlink{s}"), 1.0);
        down.weights.insert(format!("eyeBlink{s}"), 1.0);
        down.weights.insert(format!("eyeLookDown{s}"), 0.8);
    }
    insert::apply_combination_rules(&mut down.weights);
    down.eye_pitch = -0.55 * sf_face::synth::gaze_hold(1.0);
    // On the real head (the poison moves the painted-eye search, and the eyes with it).
    for pose in [&closed, &down] {
        for cam in sf_facefit::lids::eye_cameras(f, side) {
            let (seen, facing) = first.eyeball_seen(&host, pose, cam);
            assert!(
                seen <= 1,
                "{seen} of {facing} eyeball points seen through closed lids"
            );
        }
    }
}

/// FACE-02-15: the dark-elf battlemaster's fit folded the space its jaw sweeps (the field's
/// Jacobian determinant -0.33): at `jawOpen` 1 the lower lip rolled into the chin, 54 skin
/// crossings, every one in sight. With the swept space anchored, the skin is clean at jaw 1
/// and 0.6 on its HD host (or its shipped mesh without one).
#[test]
fn the_battlemaster_opens_its_jaw_without_folding_its_chin() {
    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let ict = ict_dir();
    if !ict.join("generic_neutral_mesh.obj").exists() {
        eprintln!("skip: no ICT-FaceKit at {}", ict.display());
        return;
    }
    let stem = "figure_darkelf_battlemaster_warm2";
    let template = Template::load(&ict, &["jawOpen", "mouthClose"]).unwrap();
    let host =
        match sf_facefit::host::hd_dir_shard().filter(|d| d.join(format!("{stem}.glb")).exists()) {
            Some(hd) => Host::load_hd(&corpus, stem, &hd).unwrap(),
            None => Host::load(&corpus, stem).unwrap(),
        };
    let ins = insert::build(&template, &host, &FitOptions::default(), Paint::Texture);
    let f = sf_face::v3::normalize(host.rig.frame.forward);
    let (_, side) = insert::eye_axes(&host);
    let cams = sf_facefit::lids::eye_cameras(f, side);
    for w in [1.0f32, 0.6] {
        let mut pose = insert::FacePose::one("jawOpen", w);
        pose.weights.insert("mouthClose".into(), 0.0);
        let seen = ins
            .skin_crossings_seen(&host, &pose, &cams)
            .iter()
            .filter(|c| c.counts())
            .count();
        assert_eq!(seen, 0, "jawOpen {w}: {seen} crossings in sight");
    }
}

/// FACE-02-22: a heroine's throat border stood 2-3.5 border spacings in front of the host's
/// neck; its nearest-point snap squeezed the border sideways and folded it along the jaw's path,
/// and at `jawOpen` 1 the under-jaw skin went into the throat. The re-fitted snap leaves no
/// crossing in sight and does not fold. FACE-02-32: `mediumhair_black` (rim map determinant
/// -0.88, 25 crossings) no longer folds plainly since FACE-02-31's painted mouth landmarks
/// (plain 0.20); `blondlonghairxxl` still does (plain -1.36, re-fitted 0.28; 5 crossings in
/// FACE-02-22).
#[test]
fn the_heroine_opens_her_jaw_without_folding_her_throat() {
    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let ict = ict_dir();
    if !ict.join("generic_neutral_mesh.obj").exists() {
        eprintln!("skip: no ICT-FaceKit at {}", ict.display());
        return;
    }
    let stem = "figure_hero_female_head_blondlonghairxxl";
    let template = Template::load(&ict, &["jawOpen", "mouthClose"]).unwrap();
    let host =
        match sf_facefit::host::hd_dir_shard().filter(|d| d.join(format!("{stem}.glb")).exists()) {
            Some(hd) => Host::load_hd(&corpus, stem, &hd).unwrap(),
            None => Host::load(&corpus, stem).unwrap(),
        };
    let ins = insert::build(&template, &host, &FitOptions::default(), Paint::Texture);
    let r = &ins.stats.fit;
    assert!(r.rim_fold_plain < 0.0, "plain snap {}", r.rim_fold_plain);
    assert!(r.rim_fold >= 0.0, "re-fitted snap {}", r.rim_fold);
    let f = sf_face::v3::normalize(host.rig.frame.forward);
    let (_, side) = insert::eye_axes(&host);
    let cams = sf_facefit::lids::eye_cameras(f, side);
    for w in [1.0f32, 0.6] {
        let mut pose = insert::FacePose::one("jawOpen", w);
        pose.weights.insert("mouthClose".into(), 0.0);
        let seen = ins
            .skin_crossings_seen(&host, &pose, &cams)
            .iter()
            .filter(|c| c.counts())
            .count();
        assert_eq!(seen, 0, "jawOpen {w}: {seen} crossings in sight");
    }
}

/// FACE-02-15: FACE-01's rig of blacktail2 put the nose on the chin (the template went in
/// upside down) and the elf ranger's chin at the back of its hood; the checked rig is a face.
#[test]
fn a_rig_that_is_not_a_face_is_found_again() {
    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    use sf_facefit::rigcheck::{RigShape, RigSource};
    for (stem, source) in [
        ("figure_hero_female_head_blacktail2", RigSource::NeckCrop),
        ("figure_elf_ranger_warm", RigSource::FaceSubmesh),
        ("figure_hero_male_head_bald", RigSource::Whole),
    ] {
        let host = Host::load(&corpus, stem).unwrap();
        assert_eq!(host.rig_repair.source, source, "{stem}");
        assert!(!host.rig_repair.failed, "{stem}");
        let shape = RigShape::of(&host.rig);
        assert!(shape.plausible(), "{stem}: {shape:?}");
        // Upright: the eyes above the nose tip, the nose above the mouth, along the frame's up.
        let l = &host.rig.landmarks;
        let up = host.rig.frame.up;
        let h = |p: [f32; 3]| sf_face::v3::dot(p, up);
        assert!(h(l.eye_left.pos) > h(l.nose_tip.pos), "{stem}");
        assert!(h(l.nose_tip.pos) > h(l.mouth_centre.pos), "{stem}");
    }
    // A clean rig is left as FACE-01 found it.
    let bald = Host::load(&corpus, "figure_hero_male_head_bald").unwrap();
    assert!(bald.rig_repair.untouched());
}
