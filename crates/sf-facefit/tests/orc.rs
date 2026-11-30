// SPDX-License-Identifier: GPL-3.0-or-later
//! The orc variant of the face template (`docs/spec/FACE-02.md`, FACE-02-27). The template tests
//! skip without the ICT-FaceKit checkout; the host tests without the corpus.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_facefit::host::{corpus_dir, hd_dir_shard, ict_dir, Host};
use sf_facefit::ict::Template;
use sf_facefit::orc::{self, FacePoints, Warp};
use sf_facefit::v3;

#[test]
fn the_race_in_the_stem_picks_the_variant() {
    for stem in [
        "figure_orc_worker_cold2",
        "figure_orc_totem_warm",
        "figure_troll_worker_warm",
        "figure_npc_orc_chief",
        "FIGURE_ORC_FIREMASTER_COLD",
    ] {
        assert!(orc::is_orcish(stem), "{stem}");
    }
    for stem in [
        "figure_hero_male_head_bald",
        "figure_dwarf_worker_cold2",
        "figure_npc_darkelf_sorcerer_fire",
        "figure_human_orcish",
        "orc_worker",
        "figure_npc_gladiator",
    ] {
        assert!(!orc::is_orcish(stem), "{stem}");
    }
}

#[test]
fn only_orc_heads_change_their_template_hash() {
    assert_eq!(orc::template_hash("figure_hero_male_head_bald", 42), 42);
    assert_ne!(orc::template_hash("figure_orc_worker_cold2", 42), 42);
    assert_eq!(
        orc::template_hash("figure_orc_worker_cold2", 42),
        orc::template_hash("figure_troll_worker_warm", 42)
    );
}

#[test]
fn a_warp_moves_its_points_exactly_and_fades_away() {
    let moves = [
        ([0.0, 0.0, 0.0], [0.5, 0.0, 0.0]),
        ([2.0, 0.0, 0.0], [0.0, -0.3, 0.0]),
        ([0.0, 2.0, 0.0], [0.0, 0.0, 0.0]),
    ];
    let w = Warp::through(&moves, 1.5);
    for (p, d) in moves {
        assert!(v3::len(v3::sub(w.at(p), d)) < 1e-4, "{p:?}");
    }
    assert!(v3::len(w.at([40.0, 0.0, 0.0])) < 1e-6);
}

/// FACE-02-35: the fang band from its landmarks - the mouth line through both corners and the
/// middle, the band's reach closing towards the corners, the mirror across the nearer edge.
#[test]
fn the_fang_band_runs_through_the_corners_and_mirrors_across_its_edges() {
    let axes = orc::Axes {
        side: [1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        forward: [0.0, -1.0, 0.0],
        hw: 1.0,
    };
    // Corners at (-0.25, -0.02) and (0.26, +0.02): the line through them and the middle.
    let (s0, u0, s1, u1) = (-0.25f32, -0.02f32, 0.26f32, 0.02f32);
    let det = s0 * s1 * (s1 - s0);
    let band = orc::FangBand {
        axes,
        centre: [0.0; 3],
        line: (
            (u0 * s1 * s1 - u1 * s0 * s0) / det,
            (s0 * u1 - s1 * u0) / det,
        ),
        ends: (s0, s1),
        top: 0.05,
        bottom: 0.06,
    };
    assert!((band.line_at(s0) - u0).abs() < 1e-6);
    assert!((band.line_at(s1) - u1).abs() < 1e-6);
    assert_eq!(band.line_at(0.0), 0.0);
    assert_eq!(band.reach(0.0), 1.0);
    assert!(band.reach(0.2) > 0.6 && band.reach(0.2) < 1.0);
    assert_eq!(band.reach(orc::FANG_BAND_REACH * s1 + 0.001), 0.0);
    let at = |s: f32, u: f32| [s, 0.0, u];
    assert!(band.covers(at(0.0, 0.04)) && band.covers(at(0.0, -0.05)));
    assert!(!band.covers(at(0.0, 0.07)) && !band.covers(at(0.0, -0.08)));
    assert!(!band.covers(at(0.3, 0.0)));
    // Mirrored across the top edge (with the margin) for the upper half, the bottom for the lower.
    let top = 0.05 + orc::FANG_BAND_MARGIN;
    let m = band.mirror(at(0.0, 0.01)).unwrap();
    assert!((m[2] - (2.0 * top - 0.01)).abs() < 1e-6, "{m:?}");
    let bottom = -(0.06 + orc::FANG_BAND_MARGIN);
    let m = band.mirror(at(0.0, -0.02)).unwrap();
    assert!((m[2] - (2.0 * bottom + 0.02)).abs() < 1e-6, "{m:?}");
    // The band's points: its top, line and bottom at the middle.
    assert!((band.point(0.0, 1.0)[2] - 0.05).abs() < 1e-6);
    assert!((band.point(0.0, -1.0)[2] + 0.06).abs() < 1e-6);
}

/// FACE-02-35: on worker_cold2 the band its measured landmarks give holds its painted teeth:
/// the band's upper half is far more saturated (yellow teeth, red gaps) than the green-grey
/// skin above it, which FACE-02-29's brightness test could not separate.
#[test]
fn worker_cold2s_fang_band_holds_its_painted_teeth() {
    let Some(h) = host("figure_orc_worker_cold2") else {
        eprintln!("skip: no corpus or models_hd");
        return;
    };
    let band = orc::FangBand::of(&h).expect("band");
    assert!((0.03..0.07).contains(&band.top), "{band:?}");
    assert!((0.03..0.08).contains(&band.bottom), "{band:?}");
    assert!(band.ends.0 < -0.2 && band.ends.1 > 0.2, "{band:?}");
    let grid = sf_facefit::surface::TriGrid::new(&h.smooth.positions, &h.smooth.triangles);
    let image = h.texture.as_ref().unwrap();
    let saturation = |frac: (f32, f32)| {
        let mut sum = (0.0f32, 0usize);
        for i in -10..=10 {
            let s = i as f32 * 0.015;
            for k in 0..5 {
                let f = frac.0 + (frac.1 - frac.0) * k as f32 / 4.0;
                let p = band.point(s, f);
                let from = v3::add(p, v3::scale(band.axes.forward, 0.5 * band.axes.hw));
                let Some(hit) =
                    grid.ray_ahead(from, v3::scale(band.axes.forward, -1.0), band.axes.hw)
                else {
                    continue;
                };
                let uv = h.smooth.uv_at(hit.triangle, hit.bary);
                let c = image.sample_bilinear(uv[0], uv[1]);
                let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
                sum.0 += if mx > 1e-3 { (mx - mn) / mx } else { 0.0 };
                sum.1 += 1;
            }
        }
        sum.0 / sum.1.max(1) as f32
    };
    let (teeth, skin) = (saturation((0.1, 0.9)), saturation((1.6, 2.4)));
    assert!(teeth > 1.5 * skin, "teeth {teeth} skin {skin}");
}

/// FACE-02-35: a painted row of teeth off the lips is found on the halite chief only - not on
/// heads whose painted teeth lie on their lip line (Rohan undead, the demolisher) nor on the
/// gladiator's cage helmet.
#[test]
fn a_painted_row_of_teeth_off_the_lips_is_the_halite_chiefs() {
    let stems = [
        "figure_dwarf_clan_halite_chief",
        "figure_boss_rohan_undead",
        "figure_dwarf_demolisher_cold2",
        "figure_npc_gladiator",
        "figure_hero_male_head_bald",
    ];
    let hosts: Vec<Host> = stems.iter().filter_map(|s| host(s)).collect();
    if hosts.len() < stems.len() {
        eprintln!("skip: no corpus or models_hd");
        return;
    }
    let found: Vec<bool> = hosts
        .iter()
        .map(|h| orc::painted_teeth(h).is_some())
        .collect();
    assert_eq!(found, vec![true, false, false, false, false]);
}

/// FACE-02-38: the halite chief's mouth moves onto its painted row of bared teeth - the rig's
/// mouth centre, lips, corners and chin together, the lips keeping their spacing - and a moved
/// host finds no row off its lips any more; a head without such a row is not moved.
#[test]
fn the_chiefs_mouth_moves_onto_its_painted_teeth() {
    let (Some(chief), Some(bald)) = (
        host("figure_dwarf_clan_halite_chief"),
        host("figure_hero_male_head_bald"),
    ) else {
        eprintln!("skip: no corpus or models_hd");
        return;
    };
    assert!(orc::bare_painted_mouth(&bald).is_none());
    let row = orc::painted_teeth(&chief).expect("row");
    let moved = orc::bare_painted_mouth(&chief).expect("moved");
    let (a, b) = (&chief.rig.landmarks, &moved.rig.landmarks);
    let up = v3::normalize(chief.rig.frame.up);
    let hw = chief.rig.head_width;
    let height = |p: [f32; 3]| v3::dot(p, up) / hw;
    // The mouth centre lies on the row, 0.1 head widths under the rig's.
    assert!((height(b.mouth_centre.pos) - height(row.centre)).abs() < 0.005);
    assert!(height(a.mouth_centre.pos) - height(b.mouth_centre.pos) > 0.08);
    let spacing = |l: &sf_face::rig::Landmarks| height(l.upper_lip.pos) - height(l.lower_lip.pos);
    assert!((spacing(a) - spacing(b)).abs() < 0.005);
    assert!(height(b.chin.pos) < height(b.lower_lip.pos));
    assert!(moved.bared_teeth.is_some());
    assert!(orc::painted_teeth(&moved).is_none());
    assert!(orc::bare_painted_mouth(&moved).is_none());
}

fn template() -> Option<Template> {
    let ict = ict_dir();
    if !ict.join("generic_neutral_mesh.obj").exists() {
        eprintln!("skip: no ICT-FaceKit at {}", ict.display());
        return None;
    }
    Some(Template::load(&ict, &["jawOpen"]).unwrap())
}

#[test]
fn the_variant_has_the_orc_proportions_the_jaw_carries() {
    let Some(t) = template() else { return };
    let own = FacePoints::of_template(t.neutral()).proportions();
    let to = orc::carried(&t, &orc::ORC);
    assert_eq!((to.lower_lip, to.lip_step), (own.lower_lip, own.lip_step));
    let v = orc::variant(&t, &to);
    let got = FacePoints::of_template(v.neutral()).proportions();
    for (name, a, b) in [
        ("mouth_width", got.mouth_width, orc::ORC.mouth_width),
        ("nose_drop", got.nose_drop, orc::ORC.nose_drop),
        ("lip_drop", got.lip_drop, orc::ORC.lip_drop),
        ("nose_out", got.nose_out, orc::ORC.nose_out),
        ("lower_lip", got.lower_lip, own.lower_lip),
        ("lip_step", got.lip_step, own.lip_step),
    ] {
        assert!((a - b).abs() < 0.01, "{name}: {a} against {b}");
    }
    // Same topology; the jaw still opens; its own mouth stays inside its skin.
    assert_eq!(v.neutral().len(), t.neutral().len());
    assert_eq!(v.mesh.triangles, t.mesh.triangles);
    assert!(v.shapes["jawOpen"].iter().any(|d| v3::len(*d) > 0.5));
    assert_eq!(orc::self_poke(&t, &to), 0.0);
    // A lower lip stretched to the orcs' fang band does not stay inside (the reason for
    // `carried`).
    assert!(orc::self_poke(&t, &orc::ORC) > 0.05);
}

fn host(stem: &str) -> Option<Host> {
    let corpus = corpus_dir()?;
    let dir = hd_dir_shard()?;
    Host::load_hd(&corpus, stem, &dir).ok()
}

#[test]
fn the_workers_tusks_are_found_and_the_totems_painted_fangs_are_not() {
    let (Some(a), Some(b), Some(c)) = (
        host("figure_orc_worker_advanced_cold2"),
        host("figure_orc_worker_cold2"),
        host("figure_orc_totem_warm"),
    ) else {
        eprintln!("skip: no corpus or models_hd");
        return;
    };
    for h in [&a, &b] {
        let tusks = orc::tusks(h);
        assert_eq!(tusks.len(), 2, "{}", h.stem);
        assert!(tusks.iter().all(|t| t.triangles.len() == 14));
        // One each side.
        assert!(tusks[0].centre[0] * tusks[1].centre[0] < 0.0);
    }
    assert!(orc::tusks(&c).is_empty());
}

/// FACE-02-29: at jawOpen 1 each tusk moves as one piece, down and back with the jaw beside
/// it (not the chin's swing) and not sideways.
#[test]
#[ignore = "heavy: fits two orc heads, about 4 min in debug"]
fn the_tusks_move_rigidly_with_the_jaw_beside_them() {
    use sf_facefit::fit::FitOptions;
    use sf_facefit::insert::{self, eye_axes, FacePose, Paint};
    let Some(full) = Template::load(&sf_facefit::host::ict_dir(), &sf_facefit::ict::EXPRESSIONS)
        .ok()
        .filter(|_| corpus_dir().is_some())
    else {
        eprintln!("skip: no template or corpus");
        return;
    };
    for stem in [
        "figure_orc_worker_advanced_cold2",
        "figure_orc_worker_cold2",
    ] {
        let Some(h) = host(stem) else {
            eprintln!("skip: no models_hd");
            return;
        };
        let template = orc::variant_for(stem, &full).expect("orc");
        let mut ins = insert::build(&template, &h, &FitOptions::default(), Paint::Texture);
        assert_eq!(orc::attach_tusks(&h, &mut ins), 2, "{stem}");
        let posed = ins.posed(&FacePose::one("jawOpen", 1.0), eye_axes(&h));
        let motion = ins.host_motion(&posed);
        let axes = orc::Axes::of(&h);
        let own: std::collections::BTreeSet<u32> = orc::tusks(&h)
            .iter()
            .flat_map(|t| t.triangles.iter().map(|x| *x as u32))
            .collect();
        let s = &ins.surface;
        let tusk_vertices: std::collections::BTreeSet<u32> = (0..s.triangles.len())
            .filter(|t| own.contains(&s.origin[*t]))
            .flat_map(|t| s.triangles[t])
            .collect();
        let carried: Vec<_> = ins
            .wraps
            .iter()
            .filter(|w| tusk_vertices.contains(&w.vertex))
            .collect();
        assert!(carried.len() > 100, "{stem}: {}", carried.len());
        for w in carried {
            assert_eq!(w.weight, 1.0);
            let m = motion.host[w.vertex as usize];
            let (s, u, f) = (
                v3::dot(m, axes.side) / axes.hw,
                v3::dot(m, axes.up) / axes.hw,
                v3::dot(m, axes.forward) / axes.hw,
            );
            assert!(s.abs() < 0.02, "{stem}: sideways {s}");
            assert!((-0.15..-0.02).contains(&u), "{stem}: down {u}");
            assert!((-0.15..0.0).contains(&f), "{stem}: back {f}");
        }
        // The eyeballs take the painted glow (yellow, orange): warm, no white.
        assert_eq!(orc::paint_eyes(&h, &mut ins), 2, "{stem}");
        for eye in &ins.eyes {
            let px: Vec<&[u8]> = eye.image.rgba.chunks(4).filter(|p| p[3] > 0).collect();
            let mean = |k: usize| px.iter().map(|p| f32::from(p[k])).sum::<f32>() / px.len() as f32;
            let (r, g, b) = (mean(0), mean(1), mean(2));
            assert!(r > 1.5 * b && g > 1.2 * b, "{stem}: eyeball {r} {g} {b}");
        }
        // The teeth take a picture of their own; a human head keeps none.
        assert!(ins.teeth.is_none());
        assert!(orc::paint_teeth(&h, &mut ins), "{stem}");
        assert!(
            ins.teeth.as_ref().is_some_and(|t| t.covered > 1000),
            "{stem}"
        );
        // FACE-02-35: the upper lip parted over the band's upper half.
        let parted = ins.stats.lips_parted.expect("parted");
        assert!(
            parted.upper > 0.1 && parted.bared.top > 0.02,
            "{stem}: {parted:?}"
        );
        // ... and the M/B/P pose (its presses, the jaw shut) closes it again: the inner lips'
        // gap at the middle goes from open to closed or pressed (as a human head's, ~-0.01).
        {
            let mut mbp = FacePose::default();
            mbp.weights.insert("mouthPress_L".into(), 0.55);
            mbp.weights.insert("mouthPress_R".into(), 0.55);
            let lm = |posed: &[[f32; 3]], k: usize| {
                let src = sf_facefit::ict::LANDMARK_68[k];
                posed[ins.source.iter().position(|s| *s == src).unwrap()]
            };
            let gap = |p: &FacePose| {
                let posed = ins.posed(p, eye_axes(&h));
                v3::dot(v3::sub(lm(&posed, 62), lm(&posed, 66)), axes.up) / axes.hw
            };
            let (rest, closed) = (gap(&FacePose::default()), gap(&mbp));
            assert!(rest > 0.02, "{stem}: rest gap {rest}");
            assert!(
                (-0.04..0.005).contains(&closed),
                "{stem}: M/B/P gap {closed}"
            );
        }
        // worker_cold2's teeth carry its yellow paint (FACE-02-29: they came out dark).
        if stem == "figure_orc_worker_cold2" {
            let teeth = ins.teeth.as_ref().unwrap();
            // The brightest tenth: the front crowns (the rest lies deep in the cavity's shade or
            // under the gums and lips).
            let mut px: Vec<&[u8]> = teeth.image.rgba.chunks(4).filter(|p| p[3] > 0).collect();
            let lum = |p: &[u8]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
            px.sort_by_key(|p| std::cmp::Reverse(lum(p)));
            px.truncate(px.len() / 10);
            let mean = |k: usize| px.iter().map(|p| f32::from(p[k])).sum::<f32>() / px.len() as f32;
            let (r, g, b) = (mean(0), mean(1), mean(2));
            eprintln!("{stem}: teeth mean {r} {g} {b}");
            assert!(r > 1.2 * b && g > 1.2 * b, "{stem}: teeth {r} {g} {b}");
        }
    }
}
