// SPDX-License-Identifier: GPL-3.0-or-later
//! Stage S5's measuring tool (FACE-02-27): `orc <out_dir> <stem>...` with `SPELLFORCE_CORPUS`
//! (and `OPENFORCE_MODELS_HD`) set. Per head it prints the rig's landmarks in the face frame,
//! the connected pieces of the face surface, and the paint profile below the nose (what
//! the fang band lies in, `orc::FangBand`). A tool, not a gate; point it under `target\`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_facefit::host::{self, Host};
use sf_facefit::ict::Template;
use sf_facefit::orc::{self, luminance, Axes, FacePoints};
use sf_facefit::surface::TriGrid;
use sf_facefit::v3;

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let mut args = std::env::args().skip(1);
    let _out = args.next().expect("out dir");
    let template = Template::load(&host::ict_dir(), &["jawOpen"]).expect("template");
    let t = FacePoints::of_template(template.neutral()).proportions();
    println!("template proportions {t:?}");
    // The lower-lip search of the variant (`orc::reachable`).
    let mut to = orc::ORC;
    while to.lower_lip > t.lower_lip - 1e-6 {
        println!(
            "  lower lip {:.3}: self poke {:.4} eye spans",
            to.lower_lip,
            orc::self_poke(&template, &to)
        );
        to.lower_lip -= 0.02;
    }
    let r = orc::carried(&template, &orc::ORC);
    println!("carried {r:?}");
    let v = orc::variant(&template, &r);
    println!(
        "variant proportions {:?}",
        FacePoints::of_template(v.neutral()).proportions()
    );
    for stem in args {
        let host = match host::hd_dir() {
            Some(d) => Host::load_hd(&corpus, &stem, &d).or_else(|_| Host::load(&corpus, &stem)),
            None => Host::load(&corpus, &stem),
        };
        let mut host = match host {
            Ok(h) => h,
            Err(e) => {
                println!("{stem}: {e}");
                continue;
            }
        };
        // The player's override, as `face.insert` reads it (`faces/overrides/<stem>.json`).
        if let Some(dir) = std::env::var_os("OVERRIDE_DIR") {
            let path = std::path::Path::new(&dir).join(format!("{stem}.json"));
            if let Ok(text) = std::fs::read_to_string(&path) {
                host.set_user_override(&text).expect("override");
                println!("{stem}: override {}", path.display());
            }
        }
        // FACE-02-38: the mouth on a painted row of bared teeth, as `pipeline::run` moves it
        // (`DETECT` reads the unmoved rig).
        if std::env::var_os("DETECT").is_none() {
            if let Some(moved) = orc::bare_painted_mouth(&host) {
                println!("{stem}: mouth moved onto the painted row of bared teeth");
                host = moved;
            }
        }
        let p = FacePoints::of_fit_targets(&template, &host).proportions();
        println!("{stem} proportions {p:?}");
        if std::env::var_os("DETECT").is_some() {
            println!(
                "DETECT {stem} {:?}",
                orc::painted_teeth(&host).map(|b| (b.top, b.ends))
            );
            continue;
        }
        if std::env::var_os("PROPS_ONLY").is_some() {
            continue;
        }
        if std::env::var_os("TUSKS").is_some() {
            tusk_report(&host);
            continue;
        }
        if std::env::var_os("EYES").is_some() {
            painted_eyes(&host);
            continue;
        }
        if std::env::var_os("SHEET").is_some() {
            sheets::write(&host, std::path::Path::new(&_out));
            continue;
        }
        if std::env::var_os("LMS").is_some() {
            landmark_residuals(&host);
            continue;
        }
        if std::env::var_os("MOUTH").is_some() {
            mouth_mesh(&host);
            continue;
        }
        report(&host);
    }
}

/// The tusks found, and how the attached insert moves them at `jawOpen` 1.
fn tusk_report(host: &Host) {
    use sf_facefit::fit::FitOptions;
    use sf_facefit::insert::{self, eye_axes, FacePose, Paint};
    let full = Template::load(&host::ict_dir(), &sf_facefit::ict::EXPRESSIONS).expect("template");
    let template = orc::variant_for(&host.stem, &full).unwrap_or(full);
    let axes = Axes::of(host);
    let nose = host.rig.landmarks.nose_tip.pos;
    for t in orc::tusks(host) {
        println!(
            "  tusk {} tris s {:+.2}..{:+.2} u {:+.2}..{:+.2} f {:+.2}..{:+.2}",
            t.triangles.len(),
            t.lo[0],
            t.hi[0],
            t.lo[1],
            t.hi[1],
            t.lo[2],
            t.hi[2]
        );
    }
    let mut ins = insert::build(&template, host, &FitOptions::default(), Paint::Texture);
    for t in orc::tusks(host) {
        let patched = t.triangles.iter().filter(|i| ins.patched[**i]).count();
        println!(
            "  tusk at s {:+.2}: {patched} of {} triangles in the patch",
            t.centre[0],
            t.triangles.len()
        );
    }
    // Where each tusk meets the rest of the surface, before the attachment: its ring (vertices
    // other triangles also use) and how the insert's own wraps move it at jawOpen 1.
    {
        let open = FacePose::one("jawOpen", 1.0);
        let posed = ins.posed(&open, eye_axes(host));
        let motion = ins.host_motion(&posed);
        let s = &ins.surface;
        let hwv = |m: [f32; 3]| {
            [
                v3::dot(m, axes.side) / axes.hw,
                v3::dot(m, axes.up) / axes.hw,
                v3::dot(m, axes.forward) / axes.hw,
            ]
        };
        for t in orc::tusks(host) {
            let own: std::collections::BTreeSet<u32> =
                t.triangles.iter().map(|x| *x as u32).collect();
            let mut inner = std::collections::BTreeSet::new();
            let mut other = std::collections::BTreeSet::new();
            let (mut tris, mut kept) = (0, 0);
            let kept_set: std::collections::BTreeSet<usize> =
                ins.stitch.kept.iter().copied().collect();
            for (k, tri) in s.triangles.iter().enumerate() {
                let o = s.origin.get(k).copied().unwrap_or(u32::MAX);
                if own.contains(&o) {
                    tris += 1;
                    kept += usize::from(kept_set.contains(&k));
                    inner.extend(tri.iter().copied());
                } else {
                    other.extend(tri.iter().copied());
                }
            }
            let ring: Vec<u32> = inner.intersection(&other).copied().collect();
            let wrapped = |v: u32| ins.wraps.iter().find(|w| w.vertex == v).map(|w| w.weight);
            println!(
                "  tusk s {:+.2}: {tris} surface tris ({kept} kept), {} vertices, ring {}",
                t.centre[0],
                inner.len(),
                ring.len()
            );
            for v in ring.iter().step_by(12) {
                let p = axes.local(nose, s.positions[*v as usize]);
                let m = hwv(motion.host[*v as usize]);
                println!(
                    "   {} s {:+.2} u {:+.2} f {:+.2} wrap {:?} moves {:+.3} {:+.3} {:+.3}",
                    if ring.contains(v) { "ring " } else { "inner" },
                    p[0],
                    p[1],
                    p[2],
                    wrapped(*v).map(|w| (w * 100.0).round() / 100.0),
                    m[0],
                    m[1],
                    m[2]
                );
            }
        }
    }
    // The kept patch triangles near the tusks that are not tusk: their islands and offsets.
    {
        let s = &ins.surface;
        let found = orc::tusks(host);
        let tusk_of: std::collections::BTreeSet<u32> = found
            .iter()
            .flat_map(|t| t.triangles.iter().map(|x| *x as u32))
            .collect();
        let islands = orc::uv_islands(host);
        let island_of = |o: u32| {
            islands
                .iter()
                .position(|i| i.triangles.contains(&(o as usize)))
                .unwrap_or(usize::MAX)
        };
        let skin_grid = sf_facefit::surface::TriGrid::new(&ins.positions, &ins.parts[0].triangles);
        let mut by_island: std::collections::BTreeMap<usize, (usize, f32, f32)> =
            Default::default();
        for &k in &ins.stitch.kept {
            let o = s.origin[k];
            if tusk_of.contains(&o) || !ins.patched[o as usize] {
                continue;
            }
            let c = v3::scale(
                s.triangles[k]
                    .iter()
                    .fold([0.0; 3], |a, v| v3::add(a, s.positions[*v as usize])),
                1.0 / 3.0,
            );
            let q = axes.local(nose, c);
            let near = found
                .iter()
                .any(|t| (0..3).all(|i| q[i] >= t.lo[i] - 0.12 && q[i] <= t.hi[i] + 0.12));
            if !near {
                continue;
            }
            let d = skin_grid
                .nearest(c, f32::MAX)
                .map_or(-1.0, |h| h.distance / axes.hw);
            let e = by_island.entry(island_of(o)).or_insert((0, f32::MAX, 0.0));
            e.0 += 1;
            e.1 = e.1.min(d);
            e.2 = e.2.max(d);
        }
        for (i, (n, lo, hi)) in by_island {
            let size = islands.get(i).map_or(0, |x| x.triangles.len());
            println!("  near-tusk kept: island {i} ({size} tris): {n} surface tris, skin {lo:.3}..{hi:.3} hw");
        }
    }
    let before = ins.wraps.len();
    let n = orc::attach_tusks(host, &mut ins);
    println!("  attached {n}, wraps {before} -> {}", ins.wraps.len());
    let open = FacePose::one("jawOpen", 1.0);
    let posed = ins.posed(&open, eye_axes(host));
    let motion = ins.host_motion(&posed);
    // The tusks' wraps: full weight (the insert's own wraps fall off).
    let tusk_wrap = |w: &&sf_facefit::insert::Wrap| w.weight == 1.0;
    for w in ins.wraps.iter().filter(tusk_wrap).step_by(40) {
        let p = axes.local(nose, ins.surface.positions[w.vertex as usize]);
        let m = motion.host[w.vertex as usize];
        let d = [
            v3::dot(m, axes.side) / axes.hw,
            v3::dot(m, axes.up) / axes.hw,
            v3::dot(m, axes.forward) / axes.hw,
        ];
        println!(
            "   vertex at s {:+.2} u {:+.2} f {:+.2} moves s {:+.3} u {:+.3} f {:+.3} hw (bary {:.2?})",
            p[0], p[1], p[2], d[0], d[1], d[2], w.bary
        );
    }
}

/// The painted eyes seen from the front: per eye find, the samples within 0.1 head widths
/// whose brightness is at least half the window's brightest, their centroid (as a host point,
/// the override's form) and extent, and its offset from the find.
fn painted_eyes(host: &Host) {
    let axes = Axes::of(host);
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let l = &host.rig.landmarks;
    let nose = l.nose_tip.pos;
    for (name, eye) in [("eye_left", l.eye_left.pos), ("eye_right", l.eye_right.pos)] {
        let c = axes.local(nose, eye);
        let mut samples = Vec::new();
        for i in -37i32..=37 {
            for j in -37i32..=37 {
                let (s, u) = (c[0] + i as f32 * 0.004, c[1] + j as f32 * 0.004);
                if let Some(x) = orc::sample_front(host, &grid, &axes, s, u) {
                    samples.push((s, u, x));
                }
            }
        }
        use sf_facefit::eyepaint::{chroma_distance, SKIN_CHROMA};
        let mut lums: Vec<f32> = samples.iter().map(|(_, _, x)| luminance(x.rgb)).collect();
        lums.sort_by(f32::total_cmp);
        let skin_l = lums.get(lums.len() / 2).copied().unwrap_or(0.3);
        let top = lums.last().copied().unwrap_or(0.0);
        let mut by_l: Vec<[f32; 3]> = samples.iter().map(|(_, _, x)| x.rgb).collect();
        by_l.sort_by(|a, b| luminance(*a).total_cmp(&luminance(*b)));
        let skin = by_l.get(by_l.len() / 2).copied().unwrap_or([0.3; 3]);
        let bright: Vec<_> = samples
            .iter()
            .filter(|(_, _, x)| {
                luminance(x.rgb) > skin_l
                    && chroma_distance(x.rgb, skin) > 4.0 * SKIN_CHROMA
                    && x.rgb[2] < 0.5 * x.rgb[0].min(x.rgb[1])
            })
            .collect();
        let n = bright.len().max(1) as f32;
        let (ms, mu) = bright
            .iter()
            .fold((0.0, 0.0), |a, (s, u, _)| (a.0 + s / n, a.1 + u / n));
        let lo = bright
            .iter()
            .fold([f32::MAX; 2], |a, (s, u, _)| [a[0].min(*s), a[1].min(*u)]);
        let hi = bright
            .iter()
            .fold([f32::MIN; 2], |a, (s, u, _)| [a[0].max(*s), a[1].max(*u)]);
        let rgb = bright.iter().fold([0.0f32; 3], |a, (_, _, x)| {
            [
                a[0] + x.rgb[0] / n,
                a[1] + x.rgb[1] / n,
                a[2] + x.rgb[2] / n,
            ]
        });
        let at = orc::sample_front(host, &grid, &axes, ms, mu).map(|x| x.point);
        // The window as a picture (6 px per sample, up is up, glow marked by a dot).
        let mut pic = sf_face::plot::Canvas::new(75 * 6, 75 * 6, [0, 0, 0, 255]);
        for (s, u, x) in &samples {
            let px = ((s - c[0]) / 0.004 + 37.0).round() as i32 * 6;
            let py = (37.0 - (u - c[1]) / 0.004).round() as i32 * 6;
            let col = x.rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8);
            pic.rect(px, py, px + 6, py + 6, [col[0], col[1], col[2], 255]);
        }
        for (s, u, _) in &bright {
            let px = ((s - c[0]) / 0.004 + 37.0).round() as i32 * 6 + 3;
            let py = (37.0 - (u - c[1]) / 0.004).round() as i32 * 6 + 3;
            pic.put(px, py, [255, 0, 255, 255]);
        }
        pic.dot(225.0, 225.0, 3, [0, 255, 255, 255]);
        let path = format!("{}_{name}_window.png", host.stem);
        std::fs::write(&path, pic.to_png().expect("png")).expect("write");
        println!(
            "  {name}: find s {:+.3} u {:+.3}; glow ({} samples, top lum {top:.2}, mean {rgb:.2?}) centre s {ms:+.3} u {mu:+.3} (offset {:+.3} {:+.3}), s {:+.3}..{:+.3} u {:+.3}..{:+.3}; point {:?}",
            c[0],
            c[1],
            bright.len(),
            ms - c[0],
            mu - c[1],
            lo[0],
            hi[0],
            lo[1],
            hi[1],
            at.map(|p| p.map(|x| (x * 10000.0).round() / 10000.0))
        );
    }
}

fn report(host: &Host) {
    let axes = Axes::of(host);
    let l = &host.rig.landmarks;
    let nose = l.nose_tip.pos;
    println!(
        "== {} hw {:.4} source {:?} smooth {} tris",
        host.stem,
        axes.hw,
        host.version.source,
        host.smooth.triangles.len()
    );
    for (name, p) in [
        ("eye_left", l.eye_left.pos),
        ("eye_right", l.eye_right.pos),
        ("upper_lip", l.upper_lip.pos),
        ("mouth_centre", l.mouth_centre.pos),
        ("lower_lip", l.lower_lip.pos),
        ("mouth_left", l.mouth_left.pos),
        ("mouth_right", l.mouth_right.pos),
        ("chin", l.chin.pos),
        ("jaw_pivot", l.jaw_pivot.pos),
    ] {
        let q = axes.local(nose, p);
        println!("  {name:12} s {:+.3} u {:+.3} f {:+.3}", q[0], q[1], q[2]);
    }
    let pieces = orc::pieces(host);
    println!("  pieces {}", pieces.len());
    for p in pieces.iter().take(14) {
        println!(
            "   {:5} tris centre s {:+.3} u {:+.3} f {:+.3}  s {:+.2}..{:+.2} u {:+.2}..{:+.2} f {:+.2}..{:+.2}",
            p.triangles.len(),
            p.centre[0],
            p.centre[1],
            p.centre[2],
            p.lo[0],
            p.hi[0],
            p.lo[1],
            p.hi[1],
            p.lo[2],
            p.hi[2]
        );
    }
    let islands = orc::uv_islands(host);
    println!("  uv islands {}", islands.len());
    for p in islands.iter().take(30) {
        println!(
            "   {:5} tris centre s {:+.3} u {:+.3} f {:+.3}  s {:+.2}..{:+.2} u {:+.2}..{:+.2} f {:+.2}..{:+.2}",
            p.triangles.len(),
            p.centre[0],
            p.centre[1],
            p.centre[2],
            p.lo[0],
            p.hi[0],
            p.lo[1],
            p.hi[1],
            p.lo[2],
            p.hi[2]
        );
    }
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    // Skin reference: the cheeks beside the nose.
    let mut cheek: Vec<f32> = Vec::new();
    for s in [-0.22f32, -0.18, -0.14, 0.14, 0.18, 0.22] {
        for u in [0.0f32, 0.05, 0.1] {
            if let Some(x) = orc::sample_front(host, &grid, &axes, s, u) {
                cheek.push(luminance(x.rgb));
            }
        }
    }
    cheek.sort_by(f32::total_cmp);
    let skin = cheek.get(cheek.len() / 2).copied().unwrap_or(0.3);
    println!("  cheek luminance {skin:.3}");
    println!("     u   depth  lum/skin  bright  dark  sat   row");
    let mut u = 0.10f32;
    while u > -0.95 {
        let mut lums = Vec::new();
        let mut sat = 0.0;
        let mut row = String::new();
        for k in -15..=15 {
            let s = k as f32 * 0.01;
            if let Some(x) = orc::sample_front(host, &grid, &axes, s, u) {
                let y = luminance(x.rgb);
                lums.push(y);
                let mx = x.rgb.iter().cloned().fold(0.0, f32::max);
                let mn = x.rgb.iter().cloned().fold(1.0, f32::min);
                sat += if mx > 1e-3 { (mx - mn) / mx } else { 0.0 };
                row.push(match y / skin {
                    r if r > 2.0 => '#',
                    r if r > 1.5 => '+',
                    r if r < 0.35 => '.',
                    r if r < 0.6 => ',',
                    _ => ' ',
                });
            } else {
                row.push('_');
            }
        }
        let depth = orc::sample_front(host, &grid, &axes, 0.0, u).map_or(f32::NAN, |x| x.depth);
        let n = lums.len().max(1) as f32;
        let mean = lums.iter().sum::<f32>() / n;
        let bright = lums.iter().filter(|y| **y > 1.5 * skin).count() as f32 / n;
        let dark = lums.iter().filter(|y| **y < 0.5 * skin).count() as f32 / n;
        println!(
            "  {u:+.2}  {depth:+.3}  {:.2}  {bright:.2}  {dark:.2}  {:.2}  |{row}|",
            mean / skin,
            sat / n
        );
        u -= 0.02;
    }
}

/// `LMS=1`: the fit's landmark residuals, one per landmark: distance and (side, up, forward)
/// offset of the fitted template point from its target, head widths.
fn landmark_residuals(host: &Host) {
    use sf_facefit::fit::{self, FitOptions};
    use sf_facefit::insert::{self, Paint};
    let full = Template::load(&host::ict_dir(), &sf_facefit::ict::EXPRESSIONS).expect("template");
    let template = orc::variant_for(&host.stem, &full).unwrap_or(full);
    let ins = insert::build(&template, host, &FitOptions::default(), Paint::Texture);
    let axes = Axes::of(host);
    let rotation = fit::frame_rotation(host);
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let lms = fit::landmarks(&template, host, &rotation, &grid, &mut Vec::new());
    println!(
        "  rms {:.4}; lips parted {:?}",
        ins.stats.fit.landmark_rms,
        ins.stats.lips_parted.map(|p| (p.upper, p.bared.top))
    );
    // The insert's rest (after the build's changes, the lips' parting): the first insert vertex
    // of each template vertex.
    let at_rest = |v: u32| {
        ins.source
            .iter()
            .position(|s| *s == v)
            .map_or(ins.fit.positions[v as usize], |i| ins.positions[i])
    };
    let (mut sq_fit, mut sq_rest) = (0.0f32, 0.0f32);
    for l in &lms {
        let n = l.ict.len().max(1) as f32;
        let mean = |f: &dyn Fn(u32) -> v3::V3| {
            l.ict
                .iter()
                .fold([0.0f32; 3], |a, v| v3::add(a, v3::scale(f(*v), 1.0 / n)))
        };
        let d = axes.local(l.target, mean(&|v| ins.fit.positions[v as usize]));
        let r = axes.local(l.target, mean(&at_rest));
        sq_fit += v3::dot(d, d);
        sq_rest += v3::dot(r, r);
        println!(
            "   {:14} fit {:.4} (s {:+.3} u {:+.3} f {:+.3})  rest {:.4} (u {:+.3})  weight {:.2}",
            l.name,
            v3::len(d),
            d[0],
            d[1],
            d[2],
            v3::len(r),
            r[1],
            l.weight
        );
    }
    let n = lms.len().max(1) as f32;
    println!(
        "  rms fit {:.4} rest {:.4}",
        (sq_fit / n).sqrt(),
        (sq_rest / n).sqrt()
    );
    // What ICT's lip-lowering pair would reach on top: the rest rms with the lower lip lowered.
    for w in [0.25f32, 0.5, 0.75, 1.0] {
        let shift = |i: usize| {
            ["mouthLowerDown_L", "mouthLowerDown_R"]
                .iter()
                .filter_map(|s| ins.shapes.get(*s).and_then(|d| d.get(i)))
                .fold([0.0f32; 3], |a, d| v3::add(a, v3::scale(*d, w)))
        };
        let lowered = |v: u32| {
            ins.source
                .iter()
                .position(|s| *s == v)
                .map_or(ins.fit.positions[v as usize], |i| {
                    v3::add(ins.positions[i], shift(i))
                })
        };
        let mut sq = 0.0f32;
        let mut parts = String::new();
        for l in &lms {
            let k = l.ict.len().max(1) as f32;
            let p = l.ict.iter().fold([0.0f32; 3], |a, v| {
                v3::add(a, v3::scale(lowered(*v), 1.0 / k))
            });
            let d = axes.local(l.target, p);
            sq += v3::dot(d, d);
            if l.name.contains("lip") || l.name == "mouth_centre" {
                parts += &format!(" {} {:.3}", l.name, v3::len(d));
            }
        }
        println!(
            "  lower lip lowered {w}: rest rms {:.4} ({parts})",
            (sq / n).sqrt()
        );
    }
}

/// `MOUTH=1`: the host's mesh round the mouth - its vertices (face frame from the nose tip,
/// head widths, and UV) and `<stem>_mouth_mesh.png`: the paint seen from the front with the
/// host's edges over it (magenta), the rig's mouth landmarks (cyan) and the band
/// [`orc::mouth_band`] finds (yellow lines).
fn mouth_mesh(host: &Host) {
    let axes = Axes::of(host);
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let l = &host.rig.landmarks;
    let nose = l.nose_tip.pos;
    let m = axes.local(nose, l.mouth_centre.pos);
    let (s0, s1, u0, u1) = (-0.45f32, 0.45f32, m[1] - 0.25, m[1] + 0.2);
    let step = 0.0025f32;
    let (w, h) = (((s1 - s0) / step) as i32, ((u1 - u0) / step) as i32);
    let px = 3;
    let mut pic = sf_face::plot::Canvas::new((w * px) as u32, (h * px) as u32, [0, 0, 0, 255]);
    for j in 0..h {
        for i in 0..w {
            let (s, u) = (s0 + i as f32 * step, u1 - j as f32 * step);
            if let Some(x) = orc::sample_front(host, &grid, &axes, s, u) {
                let col = x.rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8);
                pic.rect(
                    i * px,
                    j * px,
                    i * px + px,
                    j * px + px,
                    [col[0], col[1], col[2], 255],
                );
            }
        }
    }
    let to_px = |q: V3l| {
        (
            (q[0] - s0) / step * px as f32,
            (u1 - q[1]) / step * px as f32,
        )
    };
    type V3l = [f32; 3];
    let local: Vec<V3l> = host
        .smooth
        .positions
        .iter()
        .map(|p| axes.local(nose, *p))
        .collect();
    let inside = |q: &V3l| q[0] > s0 && q[0] < s1 && q[1] > u0 && q[1] < u1 && q[2] > -0.5;
    for t in &host.smooth.triangles {
        let q = t.map(|v| local[v as usize]);
        if !q.iter().any(inside) || q.iter().any(|x| x[2] < -0.6) {
            continue;
        }
        for k in 0..3 {
            let (a, b) = (to_px(q[k]), to_px(q[(k + 1) % 3]));
            pic.line(a.0, a.1, b.0, b.1, [255, 0, 255, 255]);
        }
    }
    println!("  mouth vertices (s u f | uv):");
    let mut near: Vec<usize> = (0..local.len()).filter(|v| inside(&local[*v])).collect();
    near.sort_by(|a, b| local[*a][1].total_cmp(&local[*b][1]).reverse());
    for v in near {
        let q = local[v];
        let uv = host
            .smooth
            .triangles
            .iter()
            .enumerate()
            .find_map(|(t, tri)| {
                let k = tri.iter().position(|x| *x as usize == v)?;
                host.smooth.corner_uv.get(t * 3 + k).copied()
            })
            .unwrap_or([f32::NAN; 2]);
        println!(
            "   v{v:4} s {:+.3} u {:+.3} f {:+.3} | uv {:.4} {:.4}",
            q[0], q[1], q[2], uv[0], uv[1]
        );
    }
    for p in [
        l.upper_lip.pos,
        l.mouth_centre.pos,
        l.lower_lip.pos,
        l.mouth_left.pos,
        l.mouth_right.pos,
    ] {
        let (x, y) = to_px(axes.local(nose, p));
        pic.dot(x, y, 3, [0, 255, 255, 255]);
    }
    if let Some(b) = orc::FangBand::of(host) {
        println!("  fang band {b:?}");
        let mut s = s0;
        while s < s1 {
            for frac in [-1.0f32, 0.0, 1.0] {
                let (x, y) = to_px(axes.local(nose, b.point(s, frac)));
                pic.put(x as i32, y as i32, [255, 255, 0, 255]);
            }
            s += step / 2.0;
        }
    }
    let path = format!("{}_mouth_mesh.png", host.stem);
    std::fs::write(&path, pic.to_png().expect("png")).expect("write");
    println!("  {path}");
}

/// `SHEET=1`: the before/after pictures of FACE-02-29 - `<stem>_orc_fix.png` (host | rest |
/// jaw 1 | jaw 0.6 from the front, three-quarter and side) and `<stem>_orc_close.png` (eyes,
/// mouth and the near tusk at the same four columns, close up).
mod sheets {
    use sf_face::plot::Canvas;
    use sf_face::preview::View;
    use sf_facefit::fit::FitOptions;
    use sf_facefit::host::Host;
    use sf_facefit::ict::Template;
    use sf_facefit::insert::{self, eye_axes, host_parts, FacePose, Insert, Paint};
    use sf_facefit::orc::{self, Axes};
    use sf_facefit::render::{self, blit};
    use sf_facefit::v3::{self, V3};

    const BG: [u8; 4] = [24, 26, 30, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    pub fn write(host: &Host, out: &std::path::Path) {
        let full = Template::load(&sf_facefit::host::ict_dir(), &sf_facefit::ict::EXPRESSIONS)
            .expect("template");
        let template = orc::variant_for(&host.stem, &full).unwrap_or(full);
        let mut ins = insert::build(&template, host, &FitOptions::default(), Paint::Texture);
        if std::env::var_os("NO_ADAPT").is_none() {
            orc::adapt(host, &mut ins);
        }
        // The M/B/P pose: the inner lips' gap at the middle (62 to 66 along up) and the skin
        // crossings it makes that a camera sees, against the rest.
        {
            let axes = Axes::of(host);
            let mbp = pose(-1.0);
            let lm = |posed: &[V3], k: usize| {
                let src = sf_facefit::ict::LANDMARK_68[k];
                ins.source
                    .iter()
                    .position(|s| *s == src)
                    .map_or([0.0; 3], |i| posed[i])
            };
            for (name, p) in [("rest", FacePose::default()), ("M/B/P", mbp.clone())] {
                let posed = ins.posed(&p, eye_axes(host));
                let gap = v3::dot(v3::sub(lm(&posed, 62), lm(&posed, 66)), axes.up) / axes.hw;
                println!("  {name}: inner lips' gap {gap:.4} hw");
            }
            let f = v3::normalize(host.rig.frame.forward);
            let (_, side) = eye_axes(host);
            let cams = [
                f,
                v3::add(f, v3::scale(side, 0.75)),
                v3::sub(f, v3::scale(side, 0.75)),
            ];
            let sights = ins.skin_crossings_seen(host, &mbp, &cams);
            println!(
                "  M/B/P crossings: {} total, {} made by the pose and seen",
                sights.len(),
                sights.iter().filter(|s| s.counts()).count()
            );
        }
        if let Some(p) = &ins.stats.lips_parted {
            println!(
                "  upper lip parted: weight {:.3}, bared to {:.3} hw over the mouth line",
                p.upper, p.bared.top
            );
        }
        for (k, e) in ins.stats.eye_paint.iter().enumerate() {
            let count =
                |c: sf_facefit::eyepaint::Class| e.classes.iter().filter(|x| **x == c).count();
            use sf_facefit::eyepaint::Class;
            println!(
                "  eye {k}: iris {:.2?} raw {:.2?} white {:.2?} iris samples {} (skin {} white {} dark {})",
                e.iris,
                e.iris_raw,
                e.white,
                e.iris_count,
                count(Class::Skin),
                count(Class::White),
                count(Class::Dark)
            );
        }
        // The teeth's UV layout: texels covered once and more than once (256 x 256).
        if let Some(p) = ins
            .parts
            .iter()
            .find(|p| p.part == sf_facefit::ict::Part::Teeth)
        {
            let n = 256usize;
            let mut hits = vec![0u16; n * n];
            let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
            for t in &p.triangles {
                let uv = t.map(|v| ins.uvs[v as usize]);
                for q in &uv {
                    for k in 0..2 {
                        lo[k] = lo[k].min(q[k]);
                        hi[k] = hi[k].max(q[k]);
                    }
                }
                let px = uv.map(|q| {
                    [
                        q[0].rem_euclid(1.0) * n as f32,
                        q[1].rem_euclid(1.0) * n as f32,
                    ]
                });
                let area = (px[1][0] - px[0][0]) * (px[2][1] - px[0][1])
                    - (px[1][1] - px[0][1]) * (px[2][0] - px[0][0]);
                if area.abs() < 1e-9 {
                    continue;
                }
                for y in 0..n {
                    for x in 0..n {
                        let (qx, qy) = (x as f32 + 0.5, y as f32 + 0.5);
                        let e = |a: [f32; 2], b: [f32; 2]| {
                            ((b[0] - a[0]) * (qy - a[1]) - (b[1] - a[1]) * (qx - a[0])) / area
                        };
                        if e(px[0], px[1]) >= 0.0
                            && e(px[1], px[2]) >= 0.0
                            && e(px[2], px[0]) >= 0.0
                        {
                            hits[y * n + x] += 1;
                        }
                    }
                }
            }
            let once = hits.iter().filter(|h| **h == 1).count();
            let more = hits.iter().filter(|h| **h > 1).count();
            println!(
                "  teeth uv {lo:.3?}..{hi:.3?}: {} triangles, texels once {once}, more {more}",
                p.triangles.len()
            );
            // Where the teeth lie over the fitted lip line (head widths), and the host's.
            let axes = Axes::of(host);
            let mut ext = [[f32::MAX; 3], [f32::MIN; 3]];
            for v in p.triangles.iter().flatten() {
                let q = axes.local(ins.mouth, ins.positions[*v as usize]);
                for k in 0..3 {
                    ext[0][k] = ext[0][k].min(q[k]);
                    ext[1][k] = ext[1][k].max(q[k]);
                }
            }
            let m = axes.local(ins.mouth, host.rig.landmarks.mouth_centre.pos);
            let ul = axes.local(ins.mouth, host.rig.landmarks.upper_lip.pos);
            let ll = axes.local(ins.mouth, host.rig.landmarks.lower_lip.pos);
            println!(
                "  teeth over the fitted lip line: {:.3?}..{:.3?}; host mouth {m:.3?} upper lip {ul:.3?} lower lip {ll:.3?}",
                ext[0], ext[1]
            );
            let grid =
                sf_facefit::surface::TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
            println!("  fang band {:?}", orc::FangBand::of(host));
            // The front teeth column: height, depth and whether the jaw moves it.
            if let Some(jaw) = ins.shapes.get("jawOpen") {
                let mut vs: Vec<u32> = p.triangles.iter().flatten().copied().collect();
                vs.sort_unstable();
                vs.dedup();
                let mut col: Vec<(f32, f32, bool)> = vs
                    .iter()
                    .map(|v| {
                        let q = axes.local(ins.mouth, ins.positions[*v as usize]);
                        (q, v3::len(jaw[*v as usize]) > 0.01 * axes.hw)
                    })
                    .filter(|(q, _)| q[0].abs() < 0.03)
                    .map(|(q, m)| (q[1], q[2], m))
                    .collect();
                col.sort_by(|a, b| b.0.total_cmp(&a.0));
                for c in col.iter().step_by((col.len() / 40).max(1)) {
                    println!("   front teeth u {:+.3} f {:+.3} jaw {}", c.0, c.1, c.2);
                }
            }
            let nose = axes.local(host.rig.landmarks.nose_tip.pos, ins.mouth);
            for u in [0.08f32, 0.05, 0.03, 0.01, 0.0, -0.01, -0.03, -0.05, -0.08] {
                let row: Vec<String> = [-0.1f32, -0.05, 0.0, 0.05, 0.1]
                    .iter()
                    .map(|s| {
                        orc::sample_front(host, &grid, &axes, nose[0] + s, nose[1] + u)
                            .map_or("-".into(), |x| format!("{:.2?}", x.rgb))
                    })
                    .collect();
                println!("   paint at u {u:+.2}: {}", row.join(" "));
            }
        }
        if let Some(t) = ins
            .teeth
            .as_ref()
            .filter(|_| std::env::var_os("TEETH_PNG").is_some())
        {
            let (w, h) = (t.image.width, t.image.height);
            let mut c = Canvas::new(w, h, [0, 0, 0, 255]);
            for (i, p) in t.image.rgba.chunks(4).enumerate() {
                let (x, y) = ((i as u32 % w) as i32, (i as u32 / w) as i32);
                c.put(x, y, [p[0], p[1], p[2], 255]);
            }
            let path = out.join(format!("{}_teeth.png", host.stem));
            std::fs::write(&path, c.to_png().expect("png")).expect("write");
        }
        if std::env::var_os("ONLY_PAINT").is_some() {
            return;
        }
        let save = |c: &Canvas, name: &str| {
            let path = out.join(format!("{}_{name}.png", host.stem));
            std::fs::write(&path, c.to_png().expect("png")).expect("write");
            println!("  {}", path.display());
        };
        save(&fix(host, &ins), "orc_fix");
        save(&close(host, &ins), "orc_close");
    }

    /// `jaw` < 0: the driver's M/B/P pose at full articulation, the jaw shut (its `mouthClose`
    /// capped by the jaw, `sf_face::synth::combination_rules`).
    fn pose(jaw: f32) -> FacePose {
        if jaw < 0.0 {
            let lib = sf_face::synth::PoseLibrary::builtin().expect("library");
            let mut p = FacePose::default();
            for (i, w) in &lib.class(sf_face::track::Class::Mbp).shapes {
                p.weights.insert(sf_face::synth::SHAPES[*i].into(), *w);
            }
            p.weights.insert("jawOpen".into(), 0.0);
            p.weights.insert("mouthClose".into(), 0.0);
            return p;
        }
        let mut p = FacePose::one("jawOpen", jaw);
        p.weights.insert("mouthClose".into(), 0.0);
        p
    }

    fn azimuth_towards(dir: V3) -> f32 {
        (-dir[0]).atan2(-dir[1]).to_degrees()
    }

    /// Front, three-quarter (towards the picture's right side) and side.
    fn azimuths(host: &Host) -> [f32; 3] {
        let f = v3::normalize(host.rig.frame.forward);
        let (_, side) = eye_axes(host);
        [
            azimuth_towards(f),
            azimuth_towards(v3::normalize(v3::add(f, v3::scale(side, 0.75)))),
            azimuth_towards(side),
        ]
    }

    fn composite<'a>(host: &'a Host, ins: &'a Insert, p: &FacePose) -> Vec<render::Part<'a>> {
        let posed = ins.posed(p, eye_axes(host));
        let motion = ins.host_motion(&posed);
        let mut parts = host_parts(
            &ins.surface,
            host.texture.as_ref(),
            Some(&ins.stitch),
            Some(&motion),
        );
        parts.extend(ins.picture_parts(p, eye_axes(host)));
        parts
    }

    /// One row: the host, then the insert at rest, jaw 1 and jaw 0.6, all through `view`.
    fn row(c: &mut Canvas, host: &Host, ins: &Insert, view: View, cell: u32, y: i32) {
        let whole = host_parts(&host.smooth, host.texture.as_ref(), None, None);
        blit(c, &render::render_parts(&whole, view, cell, 2, BG), 0, y);
        for (k, jaw) in [0.0, 1.0, 0.6, -1.0].iter().enumerate() {
            let parts = composite(host, ins, &pose(*jaw));
            let pic = render::render_parts(&parts, view, cell, 2, BG);
            blit(c, &pic, (k as i32 + 1) * cell as i32, y);
        }
    }

    fn fix(host: &Host, ins: &Insert) -> Canvas {
        let cell = 420u32;
        let l = &host.rig.landmarks;
        let eyes = v3::scale(v3::add(l.eye_left.pos, l.eye_right.pos), 0.5);
        let centre = v3::lerp(l.mouth_centre.pos, eyes, 0.45);
        let mut c = Canvas::new(cell * 5, cell * 3 + 24, BG);
        let title = format!("{} - host | rest | jaw 1 | jaw 0.6 | M/B/P", host.stem);
        c.text(4, 4, 2, &title, WHITE);
        for (r, az) in azimuths(host).iter().enumerate() {
            let view = View {
                azimuth_deg: *az,
                centre,
                half_extent: 0.6 * host.rig.head_width,
            };
            row(&mut c, host, ins, view, cell, 24 + r as i32 * cell as i32);
        }
        c
    }

    /// Close-ups: the eyes from the front, the mouth from the front and three-quarter, the
    /// tusk on the three-quarter camera's side from three-quarter and side.
    fn close(host: &Host, ins: &Insert) -> Canvas {
        let cell = 420u32;
        let hw = host.rig.head_width;
        let l = &host.rig.landmarks;
        let [front, three, side] = azimuths(host);
        let eyes = v3::scale(v3::add(l.eye_left.pos, l.eye_right.pos), 0.5);
        let axes = Axes::of(host);
        let (_, eye_side) = eye_axes(host);
        // The tusk nearest the three-quarter camera.
        let toward = |t: &orc::Piece| {
            let p = axes.at(l.nose_tip.pos, t.centre[0], t.centre[1], t.centre[2]);
            (v3::dot(p, eye_side), p)
        };
        let tusk = orc::tusks(host)
            .iter()
            .map(toward)
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(l.mouth_right.pos, |t| t.1);
        let rows: [(&str, f32, V3, f32); 5] = [
            ("eyes front", front, eyes, 0.32),
            ("mouth front", front, l.mouth_centre.pos, 0.3),
            ("mouth 3/4", three, l.mouth_centre.pos, 0.3),
            ("tusk 3/4", three, tusk, 0.25),
            ("tusk side", side, tusk, 0.25),
        ];
        let mut c = Canvas::new(cell * 5, (cell + 24) * rows.len() as u32, BG);
        for (r, (name, az, centre, half)) in rows.iter().enumerate() {
            let y = r as i32 * (cell as i32 + 24);
            let title = format!(
                "{} {name} - host | rest | jaw 1 | jaw 0.6 | M/B/P",
                host.stem
            );
            c.text(4, y + 4, 2, &title, WHITE);
            let view = View {
                azimuth_deg: *az,
                centre: *centre,
                half_extent: half * hw,
            };
            row(&mut c, host, ins, view, cell, y + 24);
        }
        c
    }
}
