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

/// FACE-02-53: the pair search finds both painted eyes on heads whose eyes the one-eye search
/// missed (a brow, a hairline, an eye corner, a nostril). The places were read off pictures of
/// the paint (lane face166), head widths from the nose tip: aside and up of the plus eye, then
/// of the minus eye.
#[test]
fn both_painted_eyes_are_found_together() {
    use sf_face::v3;
    use sf_facefit::{features, surface::TriGrid};
    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    for (stem, eyes) in [
        (
            "figure_hero_female_head_blacktail2",
            [0.240, 0.245, -0.230, 0.250],
        ),
        (
            "figure_hero_female_head_brownlonghair",
            [0.180, 0.280, -0.200, 0.280],
        ),
        (
            "figure_hero_female_head_blondlonghairxxl_new",
            [0.225, 0.290, -0.235, 0.290],
        ),
        ("figure_dwarf_worker_cold2", [0.230, 0.385, -0.260, 0.380]),
        (
            "figure_dwarf_battlepriest_cold2",
            [0.240, 0.320, -0.260, 0.320],
        ),
        ("figure_elf_ranger_cold2", [0.250, 0.340, -0.270, 0.325]),
        (
            "figure_human_worker_empyria_red",
            [0.270, 0.330, -0.320, 0.320],
        ),
    ] {
        let host = Host::load(&corpus, stem).unwrap();
        let grid = TriGrid::new(&host.fit.positions, &host.fit.triangles);
        let pair = features::find_pair(&host, &grid).unwrap();
        let f = &host.rig.frame;
        let fwd = v3::normalize(f.forward);
        let up = v3::normalize(v3::sub(f.up, v3::scale(fwd, v3::dot(f.up, fwd))));
        let side = v3::cross(up, fwd);
        let nose = host.rig.landmarks.nose_tip.pos;
        for (k, eye) in pair.eyes.iter().enumerate() {
            let d = v3::sub(*eye, nose);
            let hw = host.rig.head_width;
            let at = [v3::dot(d, side) / hw, v3::dot(d, up) / hw];
            for (a, want) in at.iter().zip(&eyes[2 * k..]) {
                assert!((a - want).abs() < 0.025, "{stem} eye {k}: {at:?}");
            }
        }
    }
}

/// The heads whose modelled eyes or mouth are over [`census::TOLERANCE`] on the heads of
/// `FITTER_VERSION` 26, with the largest in-plane offset measured (mm) and why (lane face166:
/// measured again with this list empty, every head looked at beside the shipped one at four times
/// the sheets' size). A pin is a documented open item, not a rule: a head whose asset is refitted
/// must come under the tolerance or its pin lowered; a head that grows past its pin fails.
const PINNED_HEADS: &[(&str, f32, &str)] = &[
    (
        "figure_boss_rohan_on_saurian_undead",
        9.8,
        "misread: glowing eyes have no painted iris or white to find; placed by hand on the glow",
    ),
    (
        "figure_boss_rohan_undead",
        3.0,
        "over-read: the mouth is on the bared teeth",
    ),
    (
        "figure_boss_rohan_undead_ghost",
        3.0,
        "as boss_rohan_undead",
    ),
    (
        "figure_boss_rohen",
        4.7,
        "over-read: the lip line is on the paint",
    ),
    (
        "figure_darkelf_battlemaster_cold2",
        3.6,
        "black eyes, no iris to find; they fill the painted openings",
    ),
    (
        "figure_darkelf_battlemaster_warm",
        3.6,
        "as battlemaster_cold2",
    ),
    (
        "figure_darkelf_sorcerer_warm",
        4.1,
        "over-read: the arched lip line is on the paint; black eyes as battlemaster_cold2",
    ),
    (
        "figure_dwarf_clan_halite_chief",
        6.1,
        "the moustache hides the painted mouth; the opened one lies under its edge",
    ),
    (
        "figure_dwarf_demolisher_cold2",
        3.9,
        "over-read: one eye, both on the paint",
    ),
    (
        "figure_dwarf_worker_cold2",
        4.6,
        "over-read: one eye, both on the paint",
    ),
    (
        "figure_hero_female_head_headband_short_black",
        11.6,
        "misread: the lips are on the paint",
    ),
    (
        "figure_hero_female_head_ponytail_black2",
        3.4,
        "over-read: eyes on the paint",
    ),
    (
        "figure_hero_male_head_hair_beard_blond",
        4.3,
        "over-read: the lip line under the moustache is on the paint",
    ),
    (
        "figure_human_clan_utran_chief",
        3.8,
        "the visor hides the mouth; the eyes are on the paint",
    ),
    (
        "figure_human_worker_advanced_cold2",
        3.6,
        "over-read: eyes and mouth on the paint",
    ),
    (
        "figure_npc_darkelf_sorcerer_fire",
        3.4,
        "as darkelf_sorcerer_warm",
    ),
    (
        "figure_npc_elf_protector_ice",
        3.4,
        "over-read: the lip line is on the paint",
    ),
    (
        "figure_orc_worker_cold2",
        12.0,
        "misread: the mouth is on the bared teeth",
    ),
];

/// facefit65: every shipped head asset's modelled eyes and the centre of its mouth opening sit
/// on the paint of its shipped face, within [`census::TOLERANCE`] in the face's plane - so a
/// misplaced mouth fails here - except the heads pinned in [`PINNED_HEADS`]. Skips without the
/// corpus or the game folder's head assets.
#[test]
fn every_shipped_heads_eyes_and_mouth_sit_on_the_paint() {
    use sf_face::head_asset::read_glb;
    use sf_face::library::{face_sources, read_face_file};
    use sf_facefit::census;

    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
        eprintln!("skip: no curated game folder ({})", sf_assets::SHARD_HINT);
        return;
    };
    let sources = face_sources(gamedata.root());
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
    if stems.is_empty() {
        eprintln!("skip: no head assets in {}", gamedata.root().display());
        return;
    }
    let mut measured = 0usize;
    let mut over: Vec<String> = Vec::new();
    for stem in &stems {
        let Some(bytes) = read_face_file(&sources, &format!("heads/{stem}.glb")) else {
            continue;
        };
        let asset = match read_glb(&bytes) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("{stem}: head asset refused: {e}");
                continue;
            }
        };
        let host = match Host::load(&corpus, stem) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("{stem}: no host: {e}");
                continue;
            }
        };
        let m = census::measure(&host, &asset);
        let worst = m
            .eye
            .iter()
            .flatten()
            .chain(m.mouth.iter())
            .fold(0.0f32, |a, d| a.max(*d))
            * 1000.0;
        measured += 1;
        let mm = |d: Option<f32>| d.map_or("-".to_string(), |d| format!("{:.1}", d * 1000.0));
        let parts = format!(
            "eyes {} {}, mouth {}",
            mm(m.eye[0]),
            mm(m.eye[1]),
            mm(m.mouth)
        );
        match PINNED_HEADS.iter().find(|(h, _, _)| h == stem) {
            Some((_, limit, why)) if worst > limit + 1.0 => over.push(format!(
                "{stem}: {worst:.1} mm off the paint ({parts}), past its pin of {limit} mm ({why})"
            )),
            None if worst > census::TOLERANCE * 1000.0 => {
                over.push(format!("{stem}: {worst:.1} mm off the paint ({parts})"))
            }
            // A pin nothing needs any more is to be dropped.
            Some((_, limit, _)) if worst <= census::TOLERANCE * 1000.0 => {
                eprintln!("{stem}: {worst:.1} mm, its pin of {limit} mm is not needed")
            }
            _ => {}
        }
    }
    assert!(
        over.is_empty(),
        "{} heads off the paint: {over:#?}",
        over.len()
    );
    assert!(
        measured >= 100,
        "only {measured} of {} head assets measured",
        stems.len()
    );
}

/// Heads whose drawn iris is over `TOLERANCE` from the painted mean, with the limit each is
/// pinned at (irispaint71; measured again by lane face166 on the heads of `FITTER_VERSION` 26,
/// 35 heads before). They share one reading: the paint under the drawn iris is not all iris -
/// lashes and a narrow painted eye's lids make it darker, a glow's edge too, the halite chief's
/// whites paler. A pin is a documented open item: it must come down when the read improves.
const PINNED_EYES: &[(&str, f32)] = &[
    ("figure_human_clan_red_legion_soldier", 2.2),
    ("figure_hero_female_head_mediumhair_brown", 1.6),
    ("figure_human_clan_red_legion_chief", 1.4),
    ("figure_dwarf_clan_halite_chief", 1.4),
    ("figure_hero_male_head_shortcut_black", 1.4),
    ("figure_npc_darkelf_sorcerer_fire", 1.3),
    ("figure_hero_female_head_shorthair_brown1", 1.2),
    ("figure_hero_male_head_shortcut_brown", 1.2),
    ("figure_hero_male_head_old_white", 1.2),
    ("figure_npc_sleepingelf", 1.2),
    ("figure_npc_elf_wintermage_ice", 1.2),
    ("figure_boss_raith", 1.2),
    ("figure_human_clan_wulfgar_chief", 1.0),
    ("figure_hero_female_head_shorthair_dark", 1.0),
    ("figure_human_clan_briarwolves_chief", 1.0),
    ("figure_human_marksman_cold2", 1.0),
];

/// irispaint71: the drawn iris of every modelled head asset follows the painted eye of its
/// shipped head. The asset's own eyeball texture is read where it draws the iris (the vertices
/// inside the limbus, the cone the bake paints the iris in), and the shipped paint is read where
/// those vertices project onto the face. FACE-02-12's fallback drew a fixed dark brown on every
/// eye it could not classify (a glowing yellow, a solid black, a pale grey), which this fails.
#[test]
fn every_modelled_heads_drawn_iris_matches_its_painted_eye() {
    use sf_face::head_asset::{read_glb, PartKind};
    use sf_face::library::{face_sources, read_face_file};
    use sf_facefit::eyepaint;
    use sf_facefit::surface::TriGrid;

    /// Colour distance allowed between the drawn iris and the paint (ours: chroma plus the
    /// logarithm of the brightness ratio; the drawn iris carries its limbus ring and the paint
    /// is blurry at 256 px, so the two means are not equal).
    const TOLERANCE: f32 = 0.9;

    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
        eprintln!("skip: no curated game folder ({})", sf_assets::SHARD_HINT);
        return;
    };
    let sources = face_sources(gamedata.root());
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
    let mut measured = 0usize;
    let mut worst: Vec<(f32, f32, String)> = Vec::new();
    for stem in &stems {
        let Some(bytes) = read_face_file(&sources, &format!("heads/{stem}.glb")) else {
            continue;
        };
        let Ok(asset) = read_glb(&bytes) else {
            continue;
        };
        let Ok(host) = Host::load(&corpus, stem) else {
            continue;
        };
        let limit = PINNED_EYES
            .iter()
            .find(|(h, _)| h == stem)
            .map_or(TOLERANCE, |p| p.1);
        let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
        let mut off = Vec::new();
        for p in asset.primitives.iter().filter(|p| p.part == PartKind::Eye) {
            let Some(texture) = p.base_colour.and_then(|i| asset.textures.get(i)) else {
                continue;
            };
            let Some((drawn, painted)) = eyeball_colours(&host, &grid, p, texture) else {
                continue;
            };
            let d = eyepaint::colour_distance(drawn, painted);
            worst.push((
                d,
                limit,
                format!("{stem}: drawn {drawn:?} paint {painted:?}"),
            ));
            off.push(d);
        }
        if !off.is_empty() {
            measured += 1;
        }
    }
    worst.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (d, limit, what) in worst.iter().filter(|w| w.0 > w.1) {
        eprintln!("over {d:.2} (limit {limit:.2}) {what}");
    }
    let over: Vec<&(f32, f32, String)> = worst.iter().filter(|w| w.0 > w.1).collect();
    assert!(
        over.is_empty(),
        "{} eyes over their tolerance: {:?}",
        over.len(),
        over.iter().map(|w| &w.2).collect::<Vec<_>>()
    );
    assert!(
        measured >= 60,
        "only {measured} of {} modelled heads measured",
        stems.len()
    );
}

/// Heads whose drawn sclera is over [`SCLERA_TOLERANCE`] from the paint under the beside-disc
/// white rule (facepolish79), pinned at the limit measured by lane face166 on the heads of
/// `FITTER_VERSION` 26 (32 heads before). The read here finds no white where the bake did
/// (`white None`: it samples at the rig's or the find's centre, the bake at the painted eye), so
/// it expects the iris's colour; the undead's eyes glow all over (FACE-02-54).
const PINNED_SCLERA: &[(&str, f32)] = &[
    ("figure_hero_female_head_darklonghair", 2.9),
    ("figure_hero_female_head_ponytail_black2", 2.2),
    ("figure_boss_raith", 1.9),
    ("figure_hero_female_head_shorthair_brown1", 1.9),
    ("figure_hero_male_head_short_grey", 1.8),
    ("figure_npc_elf_druid_ice", 1.6),
    ("figure_hero_male_head_black_stepped", 1.3),
    ("figure_boss_rohan_on_saurian_undead", 1.1),
    ("figure_npc_darkelf_sorcerer_fire", 1.0),
];

/// Colour distance allowed between the drawn sclera and the paint (ours, as the iris
/// test's: chroma plus the logarithm of the brightness ratio).
const SCLERA_TOLERANCE: f32 = 0.9;

/// The sclera tint of `insert.rs` (mirrored: half the paint's tint over an off-white,
/// brightness held to 0.62-0.82, never past 0.92).
fn sclera_tint(c: [f32; 3]) -> [f32; 3] {
    use sf_facefit::eyepaint::lum;
    let c = [0, 1, 2].map(|k| 0.5 * c[k] + 0.5 * [0.86, 0.83, 0.79][k]);
    let l = lum(c).max(1e-3);
    let k = l.clamp(0.62, 0.82) / l;
    c.map(|x| (x * k).min(0.92))
}

/// facepolish79: the drawn sclera of every modelled head follows its painted eye - the
/// white beside the iris where the paint has one, the eye's own colour where it has none
/// (a solid black eye draws a black sclera, not a white ball round a black iris: the dark
/// elves `figure_darkelf_sorcerer_warm` and `figure_npc_darkelf_sorcerer_fire`).
#[test]
fn every_modelled_heads_drawn_sclera_matches_its_painted_eye() {
    use sf_face::head_asset::{read_glb, PartKind};
    use sf_face::library::{face_sources, read_face_file};
    use sf_face::v3::{self, V3};
    use sf_facefit::census;
    use sf_facefit::eyepaint;

    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
        eprintln!("skip: no curated game folder ({})", sf_assets::SHARD_HINT);
        return;
    };
    let sources = face_sources(gamedata.root());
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
    let mut measured = 0usize;
    let mut worst: Vec<(f32, f32, String)> = Vec::new();
    for stem in &stems {
        let Some(bytes) = read_face_file(&sources, &format!("heads/{stem}.glb")) else {
            continue;
        };
        let Ok(asset) = read_glb(&bytes) else {
            continue;
        };
        let Ok(host) = Host::load(&corpus, stem) else {
            continue;
        };
        let m = census::measure(&host, &asset);
        let Some(pair) = &m.eye_paint else {
            continue;
        };
        let limit = PINNED_SCLERA
            .iter()
            .find(|(h, _)| h == stem)
            .map_or(SCLERA_TOLERANCE, |p| p.1);
        let forward = v3::normalize(host.rig.frame.forward);
        let mut off = Vec::new();
        for p in asset.primitives.iter().filter(|p| p.part == PartKind::Eye) {
            let Some(texture) = p.base_colour.and_then(|i| asset.textures.get(i)) else {
                continue;
            };
            let Some(drawn) = eyeball_sclera(&forward, p, texture) else {
                continue;
            };
            // Pair the primitive with the census eye whose modelled eyeball centre is
            // nearer the primitive's centre.
            let mut used: Vec<u32> = p.indices.clone();
            used.sort_unstable();
            used.dedup();
            let centre: V3 = used
                .iter()
                .filter_map(|v| p.positions.get(*v as usize).copied())
                .fold([0.0f32; 3], v3::add);
            let centre = centre.map(|x| x / used.len().max(1) as f32);
            let eye = match (m.eyeball[0], m.eyeball[1]) {
                (Some(a), Some(b)) => {
                    let da = v3::len(v3::sub(centre, a));
                    let db = v3::len(v3::sub(centre, b));
                    if da <= db {
                        &pair[0]
                    } else {
                        &pair[1]
                    }
                }
                (Some(_), None) => &pair[0],
                (None, Some(_)) => &pair[1],
                (None, None) => continue,
            };
            let expected = eye.white.map_or_else(
                || eyepaint::hold_lum(eye.iris_raw, (0.05, 0.9)),
                sclera_tint,
            );
            let d = eyepaint::colour_distance(drawn, expected);
            worst.push((
                d,
                limit,
                format!(
                    "{stem}: drawn sclera {drawn:?} expected {expected:?} (white {:?})",
                    eye.white
                ),
            ));
            off.push(d);
        }
        if !off.is_empty() {
            measured += 1;
        }
    }
    worst.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (d, limit, what) in worst.iter().filter(|w| w.0 > w.1) {
        eprintln!("over {d:.2} (limit {limit:.2}) {what}");
    }
    let over: Vec<&(f32, f32, String)> = worst.iter().filter(|w| w.0 > w.1).collect();
    assert!(
        over.is_empty(),
        "{} eyes over their tolerance: {:?}",
        over.len(),
        over.iter().map(|w| &w.2).collect::<Vec<_>>()
    );
    assert!(
        measured >= 60,
        "only {measured} of {} modelled heads measured",
        stems.len()
    );
}

/// The mean colour an eyeball primitive draws its sclera in: its texture over the
/// vertices outside the limbus blend the bake paints (theta past 1.08x the limbus).
fn eyeball_sclera(
    forward: &sf_face::v3::V3,
    part: &sf_face::head_asset::HeadPrimitive,
    texture: &sf_face::head_asset::HeadTexture,
) -> Option<[f32; 3]> {
    use sf_face::v3::{self, V3};
    let mut used: Vec<u32> = part.indices.clone();
    used.sort_unstable();
    used.dedup();
    let positions: Vec<V3> = used
        .iter()
        .filter_map(|v| part.positions.get(*v as usize).copied())
        .collect();
    if positions.len() < 32 {
        return None;
    }
    let centre: V3 = positions
        .iter()
        .fold([0.0f32; 3], |a, p| v3::add(a, *p))
        .map(|x| x / positions.len() as f32);
    let apex = positions.iter().copied().max_by(|a, b| {
        v3::dot(v3::sub(*a, centre), *forward).total_cmp(&v3::dot(v3::sub(*b, centre), *forward))
    })?;
    let axis = v3::normalize(v3::sub(apex, centre));
    let mut radii: Vec<f32> = positions
        .iter()
        .filter(|p| v3::dot(v3::sub(**p, centre), axis) < 0.0)
        .map(|p| v3::len(v3::sub(*p, centre)))
        .collect();
    radii.sort_by(f32::total_cmp);
    let sclera_r = radii.get(radii.len() / 2).copied()?;
    let limbus = positions
        .iter()
        .filter(|p| {
            v3::dot(v3::sub(**p, centre), axis) > 0.0
                && v3::len(v3::sub(**p, centre)) < 0.97 * sclera_r
        })
        .map(|p| {
            v3::dot(v3::normalize(v3::sub(*p, centre)), axis)
                .clamp(-1.0, 1.0)
                .acos()
        })
        .fold(0.0f32, f32::max)
        .clamp(0.3, 0.75);
    let (mut s, mut n) = ([0.0f32; 3], 0usize);
    for v in &used {
        let i = *v as usize;
        let (Some(uv), Some(p)) = (part.uvs.get(i), part.positions.get(i)) else {
            continue;
        };
        let theta = v3::dot(v3::normalize(v3::sub(*p, centre)), axis)
            .clamp(-1.0, 1.0)
            .acos();
        if theta <= limbus * 1.08 {
            continue;
        }
        let c = texture_at(texture, *uv);
        for k in 0..3 {
            s[k] += c[k];
        }
        n += 1;
    }
    (n >= 8).then(|| s.map(|x| x / n as f32))
}

/// facepolish79: Rohen's modelled nostril cavities are not painted pure black. The bake
/// shades the cavity core toward `NOSTRIL_SHADE` of the nose skin (0.4 since this lane;
/// 0.1 before, when the harmonic fill of the dark neighbours times 0.1 gave two black
/// slots in the texture, measured minimum luminance 0.034 in the cavity's texel box).
#[test]
fn rohens_nostril_cavity_is_not_paint_black() {
    use sf_face::head_asset::{read_glb, PartKind};
    use sf_face::library::{face_sources, read_face_file};
    use sf_facefit::eyepaint::lum;

    let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
        eprintln!("skip: no curated game folder ({})", sf_assets::SHARD_HINT);
        return;
    };
    let sources = face_sources(gamedata.root());
    let stem = "figure_boss_rohen";
    let Some(bytes) = read_face_file(&sources, &format!("heads/{stem}.glb")) else {
        eprintln!("skip: no head asset {stem}");
        return;
    };
    let Ok(asset) = read_glb(&bytes) else {
        eprintln!("skip: head asset refused");
        return;
    };
    let Some(p) = asset
        .primitives
        .iter()
        .filter(|p| p.part == PartKind::Skin)
        .max_by_key(|p| p.positions.len())
    else {
        return;
    };
    let Some(texture) = p.base_colour.and_then(|i| asset.textures.get(i)) else {
        return;
    };
    // The nose tip among the skin vertices (bind space, up is +z there): frontmost near
    // the midline in the nose's height band.
    let (z0, z1) = (
        p.positions
            .iter()
            .map(|q| q[2])
            .fold(f32::INFINITY, f32::min),
        p.positions
            .iter()
            .map(|q| q[2])
            .fold(f32::NEG_INFINITY, f32::max),
    );
    let (zlo, zhi) = (z0 + 0.22 * (z1 - z0), z0 + 0.5 * (z1 - z0));
    let Some(tip) = p
        .positions
        .iter()
        .filter(|q| q[0].abs() < 0.02 && (zlo..zhi).contains(&q[2]))
        .min_by(|a, b| a[1].total_cmp(&b[1]))
        .copied()
    else {
        return;
    };
    // Down-facing cavity vertices in a small box behind/below the tip; their UVs'
    // centroid knots the texel box.
    let mut cu = 0.0f32;
    let mut cv = 0.0f32;
    let mut cn2 = 0usize;
    for (i, (q, n)) in p.positions.iter().zip(&p.normals).enumerate() {
        let d =
            ((q[0] - tip[0]).powi(2) + (q[1] - tip[1]).powi(2) + (q[2] - tip[2]).powi(2)).sqrt();
        if d < 0.022 && q[1] > tip[1] + 0.003 && q[2] < tip[2] + 0.004 && n[2] < -0.2 {
            if let Some(uv) = p.uvs.get(i) {
                cu += uv[0].rem_euclid(1.0);
                cv += uv[1].rem_euclid(1.0);
                cn2 += 1;
            }
        }
    }
    assert!(cn2 > 0, "no cavity vertices found");
    let (cu, cv) = (cu / cn2 as f32, cv / cn2 as f32);
    let mut min_lum = f32::INFINITY;
    for iu in 0..24 {
        for iv in 0..24 {
            let uv = [
                cu - 0.045 + 0.09 * iu as f32 / 23.0,
                cv - 0.045 + 0.09 * iv as f32 / 23.0,
            ];
            min_lum = min_lum.min(lum(texture_at(texture, uv)));
        }
    }
    eprintln!("rohen nostril cavity texel min luminance {min_lum:.3}");
    assert!(
        min_lum >= 0.08,
        "nostril cavity painted black (min luminance {min_lum:.3}); NOSTRIL_SHADE bake"
    );
}

/// The mean colour the eyeball primitive draws its iris in (its texture over the vertices
/// inside the limbus, as [`sf_facefit::insert`] finds it) and the mean colour of the shipped
/// paint those vertices project onto (irispaint71's test).
fn eyeball_colours(
    host: &Host,
    grid: &sf_facefit::surface::TriGrid,
    part: &sf_face::head_asset::HeadPrimitive,
    texture: &sf_face::head_asset::HeadTexture,
) -> Option<([f32; 3], [f32; 3])> {
    use sf_face::v3::{self, V3};

    let forward = v3::normalize(host.rig.frame.forward);
    let mut used: Vec<u32> = part.indices.clone();
    used.sort_unstable();
    used.dedup();
    let positions: Vec<V3> = used
        .iter()
        .filter_map(|v| part.positions.get(*v as usize).copied())
        .collect();
    if positions.len() < 32 {
        return None;
    }
    let centre = positions
        .iter()
        .fold([0.0f32; 3], |a, p| v3::add(a, *p))
        .map(|x| x / positions.len() as f32);
    let apex = positions.iter().copied().max_by(|a, b| {
        v3::dot(v3::sub(*a, centre), forward).total_cmp(&v3::dot(v3::sub(*b, centre), forward))
    })?;
    let axis = v3::normalize(v3::sub(apex, centre));
    let mut radii: Vec<f32> = positions
        .iter()
        .filter(|p| v3::dot(v3::sub(**p, centre), axis) < 0.0)
        .map(|p| v3::len(v3::sub(*p, centre)))
        .collect();
    radii.sort_by(f32::total_cmp);
    let sclera_r = radii.get(radii.len() / 2).copied()?;
    let limbus = positions
        .iter()
        .filter(|p| {
            v3::dot(v3::sub(**p, centre), axis) > 0.0
                && v3::len(v3::sub(**p, centre)) < 0.97 * sclera_r
        })
        .map(|p| {
            v3::dot(v3::normalize(v3::sub(*p, centre)), axis)
                .clamp(-1.0, 1.0)
                .acos()
        })
        .fold(0.0f32, f32::max)
        .clamp(0.3, 0.75);
    let iris: Vec<u32> = used
        .iter()
        .copied()
        .filter(|v| {
            part.positions.get(*v as usize).is_some_and(|p| {
                v3::dot(v3::normalize(v3::sub(*p, centre)), axis)
                    .clamp(-1.0, 1.0)
                    .acos()
                    < limbus
            })
        })
        .collect();
    if iris.len() < 8 {
        return None;
    }
    let (mut drawn, mut painted, mut n) = ([0.0f32; 3], [0.0f32; 3], 0usize);
    let mut painted_n = 0usize;
    // The painted eye's own ellipse round where the eyeball's centre projects: the paint there
    // is the eye's, not the lid's skin beyond it (ours, as `eyepaint::EYE_ELLIPSE`).
    let frame = &host.rig.frame;
    let side = v3::normalize(frame.right);
    let up = v3::normalize(v3::sub(
        frame.up,
        v3::scale(forward, v3::dot(frame.up, forward)),
    ));
    let eye_centre = grid
        .ray(centre, forward, 0.25 * host.rig.head_width)
        .map(|h| h.point)
        .unwrap_or(centre);
    for v in &iris {
        let i = *v as usize;
        let (Some(uv), Some(p)) = (part.uvs.get(i), part.positions.get(i)) else {
            continue;
        };
        let c = texture_at(texture, *uv);
        drawn = [0, 1, 2].map(|k| drawn[k] + c[k]);
        n += 1;
        // The shipped paint where the iris vertex projects onto the face. The painted white
        // (a sclera or a highlight) is not the iris's colour: it is left out.
        if let Some(h) = grid.ray(*p, forward, 0.25 * host.rig.head_width) {
            let d = v3::sub(h.point, eye_centre);
            let (x, y) = (v3::dot(d, side) / sclera_r, v3::dot(d, up) / sclera_r);
            if (x / 0.6).powi(2) + (y / 0.35).powi(2) > 1.0 {
                continue;
            }
            let uv = host.fit.uv_at(h.triangle, h.bary);
            if let Some(t) = &host.texture {
                let c = t.sample_bilinear(uv[0], uv[1]);
                let hi = c[0].max(c[1]).max(c[2]);
                let lo = c[0].min(c[1]).min(c[2]);
                let white =
                    hi > 1e-3 && (hi - lo) / hi < 0.25 && sf_facefit::eyepaint::lum(c) > 0.6;
                if !white {
                    painted = [0, 1, 2].map(|k| painted[k] + c[k]);
                    painted_n += 1;
                }
            }
        }
    }
    if n == 0 || painted_n == 0 {
        return None;
    }
    Some((
        drawn.map(|x| x / n as f32),
        painted.map(|x| x / painted_n as f32),
    ))
}

/// A texture's colour at `uv`, bilinear (the corner texel where the uv runs off).
fn texture_at(texture: &sf_face::head_asset::HeadTexture, uv: [f32; 2]) -> [f32; 3] {
    let (w, h) = (texture.width.max(1), texture.height.max(1));
    let x = (uv[0].clamp(0.0, 1.0) * (w - 1) as f32).max(0.0);
    let y = (uv[1].clamp(0.0, 1.0) * (h - 1) as f32).max(0.0);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let texel = |x: u32, y: u32| -> [f32; 3] {
        let i = ((y * w + x) * 4) as usize;
        [0, 1, 2].map(|k| texture.rgba.get(i + k).copied().unwrap_or(0) as f32 / 255.0)
    };
    let (a, b, c, d) = (texel(x0, y0), texel(x1, y0), texel(x0, y1), texel(x1, y1));
    [0, 1, 2].map(|k| {
        let top = a[k] + (b[k] - a[k]) * fx;
        let bot = c[k] + (d[k] - c[k]) * fx;
        top + (bot - top) * fy
    })
}

/// Avatarface80: the default female avatar's modelled face at rest. Two defects
/// (owner captures `facefit65_heads` against the shipped face): the mouth stood
/// parted showing the tongue, and a dark grey crescent ringed each eye from
/// below. Causes measured on this head: the proportion field stretches the
/// mouth vertically past its painted targets (the fitted lower lip landmark
/// 0.027 hw below its target, against 0.007-0.014 hw on the heads beside it -
/// `mouth::seal_outer` now closes that excess), and the lower lid's margin band
/// took the painted socket shadow's darkness plus the trough's shading in the
/// bake (measured bake luminance 0.34-0.44 of the cheek's - the lid lift and
/// the darkness membrane's painted-ellipse exclusion now hold it up).
/// Bounds: the fitted lower lip within 0.0125 hw of its painted target's height
/// (0.027 hw before the fix), and the lower lid band's bake luminance at least
/// 0.75 of the cheek band's below it, per eye (0.34-0.44 before).
#[test]
fn the_red_ponytails_mouth_is_closed_and_its_lower_lids_are_not_dark_rings() {
    let Some(corpus) = corpus_dir() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let ict = ict_dir();
    if !ict.join("generic_neutral_mesh.obj").exists() {
        eprintln!("skip: no ICT-FaceKit at {}", ict.display());
        return;
    }
    let stem = "figure_hero_female_head_red_ponytail";
    let template = Template::load(&ict, &sf_facefit::ict::EXPRESSIONS).unwrap();
    // The host the game draws: the HD file from a loose folder or the pack
    // (`export_head`'s gather, FACE-02-49), else the shipped mesh.
    let mut src = match sf_facefit::pipeline::gather_from_corpus(
        &corpus,
        stem,
        sf_facefit::host::hd_dir().as_deref(),
    ) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("skip: gather failed: {e}");
            return;
        }
    };
    if src.hd.is_none() {
        if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
            src.hd = gamedata
                .sources()
                .read(&format!("models_hd/{}.glb", stem.to_ascii_lowercase()));
        }
    }
    // The bounds are the drawn head's: the shipped mesh is not what the game draws.
    if src.hd.is_none() {
        eprintln!("skip: no models_hd/{stem}.glb ({})", sf_assets::SHARD_HINT);
        return;
    }
    let mut host = Host::from_bytes(
        &src.stem,
        &src.msb,
        &src.bsi,
        &src.bor,
        src.texture.as_ref().map(|t| t.1.as_slice()),
        src.hd.as_deref(),
    )
    .unwrap();
    if let Some(text) = &src.user_override {
        let _ = host.set_user_override(text);
    }
    let ins = insert::build(&template, &host, &FitOptions::default(), Paint::Texture);
    let hw = ins.fit.head_width;
    let (up, side) = insert::eye_axes(&host);
    use sf_face::v3;
    // The fitted lower lip landmark against its painted target, in height.
    let lower = ins
        .fit
        .landmarks
        .iter()
        .find(|l| l.name == "lower_lip")
        .expect("the lower lip landmark");
    let fitted = lower
        .ict
        .iter()
        .map(|v| ins.fit.positions[*v as usize])
        .fold([0.0f32; 3], v3::add);
    let fitted = v3::scale(fitted, 1.0 / lower.ict.len() as f32);
    let resid_up = v3::dot(v3::sub(fitted, lower.target), up) / hw;
    assert!(
        resid_up.abs() <= 0.0125,
        "lower lip fitted {resid_up:.4} hw from its painted target in height (before avatarface80: -0.0272)"
    );
    // The lower lid band's bake against the cheek below it, per eye.
    let skin_verts: std::collections::BTreeSet<usize> = ins
        .parts
        .iter()
        .find(|p| p.part == sf_facefit::ict::Part::Skin)
        .expect("the skin part")
        .triangles
        .iter()
        .flatten()
        .map(|v| *v as usize)
        .collect();
    let lum = |c: [f32; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    let band_mean = |ec: [f32; 3], up_lo: f32, up_hi: f32, side_max: f32| -> f32 {
        let (mut sum, mut cnt) = (0.0f32, 0usize);
        for &v in &skin_verts {
            let p = ins.positions[v];
            let r = v3::sub(p, ec);
            let u = v3::dot(r, up) / hw;
            if !(up_lo..up_hi).contains(&u) || v3::dot(r, side).abs() / hw > side_max {
                continue;
            }
            let uv = ins.uvs[v];
            sum += lum(ins.skin.image.sample_bilinear(uv[0], uv[1]));
            cnt += 1;
        }
        assert!(cnt >= 10, "band too small: {cnt}");
        sum / cnt as f32
    };
    for (k, ec) in ins.eye_centres.iter().enumerate() {
        let lid = band_mean(*ec, -0.055, -0.035, 0.04);
        let cheek = band_mean(*ec, -0.14, -0.10, 0.06);
        let ratio = lid / cheek.max(1e-6);
        assert!(
            ratio >= 0.75,
            "eye{k}: lower lid bake {lid:.3} is {ratio:.2} of the cheek's {cheek:.3} (dark crescent; before avatarface80: 0.34-0.44)"
        );
    }
}
