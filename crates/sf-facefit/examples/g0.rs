// SPDX-License-Identifier: GPL-3.0-or-later
//! The G0 spike's pictures, videos and numbers (`docs/spec/FACE-02.md`, FACE-02-10):
//! `g0 <out_dir> <stem>...` with `SPELLFORCE_CORPUS` (and `SPELLFORCE_INSTALL` for the line's
//! text) set. Per head: `<stem>_neutral_compare.png`, `<stem>_shapes.png`,
//! `<stem>_mouth_open_side.png`, `<stem>_bake_debug.png`, `<stem>_talk.mp4` (needs ffmpeg on
//! PATH) and `<stem>_report.txt`. `NO_VIDEO=1` skips the video. A tool, not a gate; it writes
//! game-derived pictures, so point it under `target\`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_face::dsp::Mono;
use sf_face::lipsync::analyse_with_text;
use sf_face::plot::Canvas;
use sf_face::preview::View;
use sf_face::synth::{face_at, Curves, PoseLibrary, SHAPES};
use sf_face::track::fnv1a64;
use sf_face::v3::{self, V3};
use sf_facefit::eyepaint;
use sf_facefit::fit::FitOptions;
use sf_facefit::host::{self, Host, Image};
use sf_facefit::ict::{Template, EXPRESSIONS, TEMPLATE_CREDIT};
use sf_facefit::insert::{
    self, cut_parts, eye_axes, host_parts, CrossingSight, FacePose, Insert, Paint,
};
use sf_facefit::render::{self, blit};

const BG: [u8; 4] = [24, 26, 30, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const YELLOW: [u8; 4] = [255, 220, 0, 255];

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    let stems: Vec<String> = args.collect();
    let t0 = std::time::Instant::now();
    let template = Template::load(&host::ict_dir(), &EXPRESSIONS).expect("template");
    println!(
        "template: {:.1}s ({TEMPLATE_CREDIT})",
        t0.elapsed().as_secs_f32()
    );
    for stem in &stems {
        let hd = host::hd_dir().filter(|_| std::env::var_os("SHIPPED_HOST").is_none());
        // The HD host when the file exists and fits; else the shipped mesh (PN preview).
        let loaded = match &hd {
            Some(dir) => Host::load_hd(&corpus, stem, dir).or_else(|e| {
                println!("{stem}: no HD host ({e}), shipped mesh");
                Host::load(&corpus, stem)
            }),
            None => Host::load(&corpus, stem),
        };
        let host = match loaded {
            Ok(h) => h,
            Err(e) => {
                println!("{stem}: {e}");
                if std::env::var_os("BATCH").is_some() {
                    use std::io::Write;
                    let tsv = out.join(format!("batch_{}.tsv", std::process::id()));
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(tsv)
                    {
                        let _ = writeln!(f, "{stem}\tload error: {e}");
                    }
                }
                continue;
            }
        };
        // `OVERRIDE_DIR`: a player override `<dir>/<stem>.json` laid over the built-in one
        // (FACE-02-22), to try one before it goes into the built-in list.
        let mut host = host;
        if let Some(dir) = std::env::var_os("OVERRIDE_DIR") {
            let path = Path::new(&dir).join(format!("{stem}.json"));
            if let Ok(text) = std::fs::read_to_string(&path) {
                match host.set_user_override(&text) {
                    Ok(()) => println!("{stem}: override {}", path.display()),
                    Err(e) => println!("{stem}: override {} refused: {e}", path.display()),
                }
            }
        }
        // FACE-02-38: the mouth on a painted row of bared teeth, as `pipeline::run` moves it.
        if let Some(moved) = sf_facefit::orc::bare_painted_mouth(&host) {
            println!("{stem}: mouth moved onto the painted row of bared teeth");
            host = moved;
        }
        let options = FitOptions::default();
        // FACE-02-27: orcs take the orc variant, as in `pipeline::run` (`PLAIN_ORC=1`: not).
        let variant = sf_facefit::orc::variant_for(stem, &template)
            .filter(|_| std::env::var_os("PLAIN_ORC").is_none());
        let (ins, open) = match &variant {
            Some(v) => sf_facefit::orc::build(
                v,
                &host,
                &options,
                Paint::Texture,
                sf_facefit::pipeline::MAX_LANDMARK_RMS,
            ),
            None => (
                insert::build(&template, &host, &options, Paint::Texture),
                None,
            ),
        };
        if let Some((_, rest)) = &open {
            println!("{stem}: open rest {rest:?}");
        }
        let template = open
            .as_ref()
            .map(|o| &o.0)
            .or(variant.as_ref())
            .unwrap_or(&template);
        if std::env::var_os("BATCH").is_some() {
            batch(&out, &host, &ins, template);
            continue;
        }
        let report = report(&host, &ins);
        println!("{report}");
        if std::env::var_os("CLOSEUP").is_some() {
            let mut c = Canvas::new(1200, 600, BG);
            let eye = host.rig.landmarks.eye_right.pos;
            let mut v = view(&host, face_azimuths(&host)[0], 0.32);
            v.centre = eye;
            let parts = composite(&host, &ins, &FacePose::default(), host.texture.as_ref());
            blit(&mut c, &render::render_parts(&parts, v, 600, 2, BG), 0, 0);
            let grey = insert::checker_for(&host);
            let _ = grey;
            let whole = host_parts(&host.smooth, host.texture.as_ref(), None, None);
            let mut pic = render::render_parts(&whole, v, 600, 2, BG);
            let l = &host.rig.landmarks;
            for (p, col) in [
                (l.eye_right.pos, [0, 255, 0, 255]),
                (l.eye_left.pos, [255, 0, 0, 255]),
            ] {
                let q = v.project(p, 600);
                pic.dot(q[0], q[1], 5, col);
            }
            for lm in ins
                .fit
                .landmarks
                .iter()
                .filter(|l| l.name.starts_with("eye"))
            {
                let q = v.project(lm.target, 600);
                pic.dot(q[0], q[1], 4, [0, 200, 255, 255]);
                let mut m = [0.0f32; 3];
                for i in &lm.ict {
                    m = v3::add(m, ins.fit.positions[*i as usize]);
                }
                let q = v.project(v3::scale(m, 1.0 / lm.ict.len() as f32), 600);
                pic.dot(q[0], q[1], 4, [255, 255, 0, 255]);
            }
            blit(&mut c, &pic, 600, 0);
            save(&c, &out.join(format!("{stem}_closeup_eye.png")));
        }
        if std::env::var_os("POKE_WHERE").is_some() {
            poke_where(&host, &ins);
        }
        if std::env::var_os("DIAG").is_some() {
            for name in ["neutral", "jawOpen", "mouthSmile_L"] {
                diag(&host, &ins, name);
            }
            save(
                &crossing_closeup(&host, &ins),
                &out.join(format!("{stem}_crossings.png")),
            );
            if std::env::var_os("ONLY_DIAG").is_some() {
                continue;
            }
        }
        std::fs::write(out.join(format!("{stem}_report.txt")), &report).unwrap();
        // `RIM_SHEET=1`: the border region at rest, three-quarter both sides and side-on
        // (FACE-02-18 before/after pictures); `ONLY_RIM` stops there.
        if std::env::var_os("RIM_SHEET").is_some() {
            let cell = 560u32;
            let mut c = Canvas::new(cell * 3, cell + 24, BG);
            let [front, three, side] = face_azimuths(&host);
            let other = 2.0 * front - three;
            let parts = composite(&host, &ins, &FacePose::default(), host.texture.as_ref());
            for (k, az) in [three, other, side].iter().enumerate() {
                let pic = render::render_parts(&parts, view(&host, *az, 0.75), cell, 2, BG);
                blit(&mut c, &pic, k as i32 * cell as i32, 24);
            }
            label(&mut c, 4, 4, stem, YELLOW);
            save(&c, &out.join(format!("{stem}_rim.png")));
            if std::env::var_os("ONLY_RIM").is_some() {
                continue;
            }
        }
        // `FIX_SHEET=1`: host | rest | jaw 1 | jaw 0.6, front, three-quarter and side (FACE-02-24
        // before/after pictures); `ONLY_FIX` stops there.
        if std::env::var_os("FIX_SHEET").is_some() {
            save(
                &fix_sheet(&host, &ins),
                &out.join(format!("{stem}_fix.png")),
            );
            if std::env::var_os("ONLY_FIX").is_some() {
                continue;
            }
        }
        if std::env::var_os("BAKE_SHEET").is_some() {
            save(
                &bake_sheet(&host, &ins),
                &out.join(format!("{stem}_bake.png")),
            );
            if std::env::var_os("ONLY_BAKE").is_some() {
                continue;
            }
        }
        if std::env::var_os("IRIS_SHEET").is_some() {
            save(
                &iris_sheet(&host, &ins),
                &out.join(format!("{stem}_iris.png")),
            );
            if std::env::var_os("ONLY_IRIS").is_some() {
                continue;
            }
        }
        if std::env::var_os("CLOSE").is_some() {
            save(
                &close_sheet(&host, &ins),
                &out.join(format!("{stem}_close.png")),
            );
            if std::env::var_os("ONLY_CLOSE").is_some() {
                continue;
            }
        }
        save(
            &neutral_compare(&host, &ins),
            &out.join(format!("{stem}_neutral_compare.png")),
        );
        save(
            &shapes_sheet(&host, &ins),
            &out.join(format!("{stem}_shapes.png")),
        );
        save(
            &eyes_sheet(&host, &ins),
            &out.join(format!("{stem}_eyes.png")),
        );
        save(
            &portrait_pair(&host, &ins),
            &out.join(format!("{stem}_portrait.png")),
        );
        save(
            &mouth_sheet(&host, &ins),
            &out.join(format!("{stem}_mouth.png")),
        );
        if std::env::var_os("ONLY_EYES").is_some() {
            continue;
        }
        save(
            &mouth_open(&host, &ins),
            &out.join(format!("{stem}_mouth_open_side.png")),
        );
        let debug = insert::build(template, &host, &options, Paint::Checker);
        save(
            &bake_debug(&host, &debug),
            &out.join(format!("{stem}_bake_debug.png")),
        );
        if std::env::var_os("NO_VIDEO").is_none() {
            talk(&corpus, &host, &ins, &out);
        }
    }
}

/// Where a shape's skin crossings are: counts by nearest landmark.
fn diag(host: &Host, ins: &Insert, name: &str) {
    let pose = if name == "neutral" {
        FacePose::default()
    } else {
        FacePose::one(name, 1.0)
    };
    let posed = ins.posed(&pose, eye_axes(host));
    let skin = &ins.parts[0].triangles;
    let same = |v: u32| ins.source[v as usize];
    let pairs = sf_facefit::check::crossing_pairs(&posed, skin, None, &same);
    let mut by: BTreeMap<String, usize> = BTreeMap::new();
    for (i, _) in &pairs {
        let t = skin[*i];
        let c = v3::scale(
            v3::add(
                v3::add(posed[t[0] as usize], posed[t[1] as usize]),
                posed[t[2] as usize],
            ),
            1.0 / 3.0,
        );
        let (best, d) = ins
            .fit
            .landmarks
            .iter()
            .map(|l| (l.name, v3::len(v3::sub(c, l.target)) / host.rig.head_width))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        let ring = t
            .iter()
            .map(|v| ins.fit.rings[ins.source[*v as usize] as usize])
            .min()
            .unwrap();
        *by.entry(format!(
            "{best} d{:.2} ring{}",
            (d * 10.0).round() / 10.0,
            ring.min(9)
        ))
        .or_default() += 1;
    }
    println!("  diag {name}: {} crossings {by:?}", pairs.len());
    // The worst poke-throughs, in the face frame relative to the mouth centre (head widths).
    let fwd = v3::normalize(host.rig.frame.forward);
    let (up, side) = eye_axes(host);
    let grid = sf_facefit::surface::TriGrid::new(&posed, skin);
    let m = host.rig.landmarks.mouth_centre.pos;
    let hw = host.rig.head_width;
    let mut worst: Vec<(f32, String)> = Vec::new();
    for p in &ins.parts[1..] {
        let mut verts: Vec<u32> = p.triangles.iter().flatten().copied().collect();
        verts.sort_unstable();
        verts.dedup();
        for v in verts.into_iter().step_by(7) {
            let q = posed[v as usize];
            if let Some(h) = grid.ray(q, fwd, 0.3 * hw) {
                let t = v3::dot(v3::sub(h.point, q), fwd);
                if t < -0.01 * hw {
                    let d = v3::sub(q, m);
                    let tri = skin[h.triangle];
                    let src = ins.source[tri[0] as usize];
                    worst.push((
                        -t / hw,
                        format!(
                            "{} at side {:.2} up {:.2} fwd {:.2} skin-src {src}",
                            p.part.label(),
                            v3::dot(d, side) / hw,
                            v3::dot(d, up) / hw,
                            v3::dot(d, fwd) / hw
                        ),
                    ));
                }
            }
        }
    }
    worst.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (d, s) in worst.iter().take(6) {
        println!("    poke {d:.3}: {s}");
    }
}

/// `POKE_WHERE=1` (FACE-02-25): `Insert::poke`'s exact test at rest and jaw 1, per part the
/// worst vertices (head widths from the mouth centre), the template vertex, and what they
/// come through (insert skin with its ring, or kept host).
fn poke_where(host: &Host, ins: &Insert) {
    let fwd = ins.forward;
    let (up, side) = eye_axes(host);
    let m = host.rig.landmarks.mouth_centre.pos;
    let hw = ins.fit.head_width;
    for w in [0.0f32, 1.0] {
        let pose = if w == 0.0 {
            FacePose::default()
        } else {
            FacePose::one("jawOpen", w)
        };
        let posed = ins.posed(&pose, eye_axes(host));
        let motion = ins.host_motion(&posed);
        let mut pos = posed.clone();
        let base = pos.len() as u32;
        pos.extend(
            ins.surface
                .positions
                .iter()
                .zip(&motion.host)
                .map(|(p, d)| v3::add(*p, *d)),
        );
        let skin_n = ins.parts[0].triangles.len();
        let mut tris = ins.parts[0].triangles.clone();
        tris.extend(
            ins.stitch
                .kept
                .iter()
                .map(|t| ins.surface.triangles[*t].map(|v| v + base)),
        );
        let grid = sf_facefit::surface::TriGrid::new(&pos, &tris);
        for p in &ins.parts[1..] {
            let mut verts: Vec<u32> = p.triangles.iter().flatten().copied().collect();
            verts.sort_unstable();
            verts.dedup();
            let mut worst: Vec<(f32, u32, usize)> = Vec::new();
            for v in verts {
                let q = pos[v as usize];
                if grid.ray_ahead(q, fwd, 0.3 * hw).is_some() {
                    continue;
                }
                if let Some(h) = grid.ray(q, fwd, 0.06 * hw) {
                    let t = v3::dot(v3::sub(h.point, q), fwd);
                    if t < 0.0 {
                        worst.push((-t / hw, v, h.triangle));
                    }
                }
            }
            worst.sort_by(|a, b| b.0.total_cmp(&a.0));
            if worst.is_empty() {
                continue;
            }
            println!(
                "  poke-where jaw {w}: {} {} vertices, worst {:.4}",
                p.part.label(),
                worst.len(),
                worst[0].0
            );
            for (d, v, t) in worst.iter().take(4) {
                let q = v3::sub(pos[*v as usize], m);
                let through = if *t < skin_n {
                    let s = ins.source[tris[*t][0] as usize] as usize;
                    format!(
                        "skin src {s} ring {}",
                        ins.fit.rings.get(s).copied().unwrap_or(0)
                    )
                } else {
                    "kept host".to_string()
                };
                println!(
                    "    {d:.4} src {} at side {:+.3} up {:+.3} fwd {:+.3} through {through}",
                    ins.source[*v as usize],
                    v3::dot(q, side) / hw,
                    v3::dot(q, up) / hw,
                    v3::dot(q, fwd) / hw
                );
            }
        }
    }
}

/// The jaw poses the crossing check looks at (FACE-02-15): open, and the contact cells' 0.6.
fn jaw_pose(w: f32) -> FacePose {
    let mut p = FacePose::one("jawOpen", w);
    p.weights.insert("mouthClose".into(), 0.0);
    p
}

/// The front and both three-quarter cameras (directions from the head to the camera).
fn sight_cameras(host: &Host) -> [V3; 3] {
    let f = v3::normalize(host.rig.frame.forward);
    let (_, side) = eye_axes(host);
    sf_facefit::lids::eye_cameras(f, side)
}

/// Where a crossing is: inside the mouth (its triangle faces away from the front at rest),
/// at a mouth corner, on the lips, or elsewhere (chin, cheek), with its sight.
fn crossing_region(host: &Host, ins: &Insert, rest: &[V3], c: &CrossingSight) -> &'static str {
    let t = c.triangles.0.map(|v| rest[v as usize]);
    let n = v3::normalize(v3::cross(v3::sub(t[1], t[0]), v3::sub(t[2], t[0])));
    let f = v3::normalize(host.rig.frame.forward);
    let hw = host.rig.head_width;
    let mid = v3::scale(v3::add(v3::add(t[0], t[1]), t[2]), 1.0 / 3.0);
    let lm = |name: &str| {
        ins.fit
            .landmarks
            .iter()
            .find(|l| l.name == name)
            .map_or([0.0; 3], |l| l.target)
    };
    let near = |p: V3, r: f32| v3::len(v3::sub(mid, p)) < r * hw;
    // Normals of the ICT skin point outward; inside the mouth they face back.
    if v3::dot(n, f) < -0.2 {
        "inner"
    } else if near(lm("mouth_plus"), 0.06) || near(lm("mouth_minus"), 0.06) {
        "corner"
    } else if near(lm("mouth_centre"), 0.12) {
        "lips"
    } else {
        "chin-cheek"
    }
}

/// The mouth at `jawOpen` 1 and 0.6, front and three-quarter, every skin self-crossing
/// marked: yellow when the jaw made it and a camera sees it, cyan when it crosses at rest too, magenta when it is hidden.
fn crossing_closeup(host: &Host, ins: &Insert) -> Canvas {
    let cell = 400u32;
    let mut c = Canvas::new(cell * 4, cell + 24, BG);
    let rest = ins.posed(&FacePose::default(), eye_axes(host));
    let az = face_azimuths(host);
    let mut text = format!(
        "{} - skin crossings (yellow: made by the jaw, seen; magenta: hidden; cyan: at rest)",
        host.stem
    );
    for (k, w) in [1.0f32, 0.6].iter().enumerate() {
        let pose = jaw_pose(*w);
        let sights = ins.skin_crossings_seen(host, &pose, &sight_cameras(host));
        let mut by: BTreeMap<(&str, bool, bool), usize> = BTreeMap::new();
        for s in &sights {
            *by.entry((crossing_region(host, ins, &rest, s), s.seen, s.at_rest))
                .or_default() += 1;
        }
        if std::env::var_os("DIAG_WHERE").is_some() {
            let (up, side) = eye_axes(host);
            let f = v3::normalize(host.rig.frame.forward);
            let m = host.rig.landmarks.mouth_centre.pos;
            let hw = host.rig.head_width;
            // The pairs that count first (made by the jaw and seen), then a sample of the rest.
            let counted = sights.iter().filter(|s| s.counts());
            let sample = sights
                .iter()
                .filter(|s| !s.counts())
                .step_by(sights.len().div_ceil(8).max(1));
            for s in counted.take(8).chain(sample) {
                if s.counts() {
                    let jaw = ins.shapes.get("jawOpen");
                    let moved = |t: [u32; 3]| {
                        t.iter()
                            .filter_map(|v| jaw.and_then(|d| d.get(*v as usize)))
                            .map(|d| v3::len(*d) / hw)
                            .fold(0.0f32, f32::max)
                    };
                    println!(
                        "    counted, jaw moves its corners up to {:.4} / {:.4} hw:",
                        moved(s.triangles.0),
                        moved(s.triangles.1)
                    );
                }
                let (a, b) = s.triangles;
                let at = |t: [u32; 3]| {
                    let p = v3::scale(
                        v3::add(
                            v3::add(rest[t[0] as usize], rest[t[1] as usize]),
                            rest[t[2] as usize],
                        ),
                        1.0 / 3.0,
                    );
                    let d = v3::sub(p, m);
                    format!(
                        "src {:?} ring {} at side {:+.3} up {:+.3} fwd {:+.3}",
                        t.map(|v| ins.source[v as usize]),
                        t.iter()
                            .map(|v| ins.fit.rings[ins.source[*v as usize] as usize])
                            .min()
                            .unwrap_or(0),
                        v3::dot(d, side) / hw,
                        v3::dot(d, up) / hw,
                        v3::dot(d, f) / hw
                    )
                };
                println!("    pair: {} X {}", at(a), at(b));
            }
        }
        let seen = sights.iter().filter(|s| s.counts()).count();
        println!(
            "  crossings jawOpen {w}: {} total, {seen} made by the jaw and seen; by (region, seen, at rest) {by:?}",
            sights.len()
        );
        text += &format!(" | jaw {w}: {} / {seen} seen", sights.len());
        let parts = composite(host, ins, &pose, host.texture.as_ref());
        for (j, a) in [az[0], az[1]].iter().enumerate() {
            // `CROSS_WIDE=1`: the whole face (FACE-02-24: crossings at the temple border).
            let wide = std::env::var_os("CROSS_WIDE").is_some();
            let mut v = view(host, *a, if wide { 0.8 } else { 0.42 });
            let l = &host.rig.landmarks;
            if !wide {
                v.centre = v3::lerp(l.mouth_centre.pos, l.chin.pos, 0.6);
            }
            let mut pic = render::render_parts(&parts, v, cell, 2, BG);
            for s in &sights {
                let q = v.project(s.point, cell);
                if s.counts() {
                    pic.dot(q[0], q[1], 3, YELLOW);
                } else if s.at_rest {
                    pic.dot(q[0], q[1], 2, [0, 220, 255, 255]);
                } else {
                    pic.dot(q[0], q[1], 2, [255, 0, 255, 255]);
                }
            }
            let x = (2 * k + j) as i32 * cell as i32;
            blit(&mut c, &pic, x, 24);
            label(&mut c, x, 24, &format!("jawOpen {w}"), YELLOW);
        }
    }
    c.text(4, 4, 2, &text, WHITE);
    c
}

fn save(c: &Canvas, path: &Path) {
    std::fs::write(path, c.to_png().unwrap()).unwrap();
    println!("  {}", path.display());
}

/// FACE-02-30: the eyes close up (host | insert, front, between the eyes) over the painted-eye
/// reads: per eye the samples, their classes (skin grey, white, dark black, iris magenta) and
/// the swatches FACE-02-12's rule / the iris now / the painted white.
fn iris_sheet(host: &Host, ins: &Insert) -> Canvas {
    let px = 6i32;
    let cell = 400u32;
    let mut c = Canvas::new(cell * 2, cell + 2 * 140 + 24, BG);
    let az = face_azimuths(host)[0];
    let mut v = view(host, az, 0.3);
    v.centre = v3::scale(v3::add(ins.eye_centres[0], ins.eye_centres[1]), 0.5);
    let whole = host_parts(&host.smooth, host.texture.as_ref(), None, None);
    blit(&mut c, &render::render_parts(&whole, v, cell, 2, BG), 0, 24);
    let parts = composite(host, ins, &FacePose::default(), host.texture.as_ref());
    blit(
        &mut c,
        &render::render_parts(&parts, v, cell, 2, BG),
        cell as i32,
        24,
    );
    label(&mut c, 4, 4, &host.stem, YELLOW);
    let to8 = |x: f32| (x.clamp(0.0, 1.0) * 255.0) as u8;
    let rgba = |k: [f32; 3]| [to8(k[0]), to8(k[1]), to8(k[2]), 255];
    for (e, paint) in ins.stats.eye_paint.iter().enumerate() {
        let y0 = cell as i32 + 24 + e as i32 * 140 + 4;
        let s = &paint.samples;
        for (i, (col, class)) in s.colours.iter().zip(&paint.classes).enumerate() {
            // Mirror across so the picture's left is the face's right, as the renders.
            let x = (s.cols - 1 - i % s.cols) as i32;
            let y = (i / s.cols) as i32;
            let k = col.map_or([0, 0, 40, 255], rgba);
            c.rect(
                4 + x * px,
                y0 + y * px,
                4 + x * px + px - 1,
                y0 + y * px + px - 1,
                k,
            );
            let m = match class {
                eyepaint::Class::Outside => k,
                eyepaint::Class::Skin => [120, 120, 120, 255],
                eyepaint::Class::White => [255, 255, 255, 255],
                eyepaint::Class::Dark => [0, 0, 0, 255],
                eyepaint::Class::Iris => [255, 0, 255, 255],
            };
            let ox = 8 + s.cols as i32 * px;
            c.rect(
                ox + x * px,
                y0 + y * px,
                ox + x * px + px - 1,
                y0 + y * px + px - 1,
                m,
            );
        }
        let sx = 16 + 2 * s.cols as i32 * px;
        for (j, sw) in [
            Some(paint.legacy),
            Some(paint.iris),
            Some(paint.iris_raw),
            paint.white,
        ]
        .iter()
        .enumerate()
        {
            if let Some(sw) = sw {
                let x = sx + j as i32 * 70;
                c.rect(x, y0 + 20, x + 60, y0 + 100, rgba(*sw));
            }
        }
        c.text(
            sx,
            y0 + 4,
            1,
            &format!("old | iris | raw | white  n={}", paint.iris_count),
            WHITE,
        );
    }
    c
}

/// FACE-02-30: close-ups of the bake, the shipped head (top) over the insert at rest (bottom):
/// eyes front, nose front and three-quarter, mouth front and three-quarter.
fn bake_sheet(host: &Host, ins: &Insert) -> Canvas {
    let l = &host.rig.landmarks;
    let az = face_azimuths(host);
    let eyes = v3::scale(v3::add(ins.eye_centres[0], ins.eye_centres[1]), 0.5);
    let cells = [
        ("eyes", eyes, az[0], 0.24),
        ("nose", l.nose_tip.pos, az[0], 0.12),
        ("nose 3/4", l.nose_tip.pos, az[1], 0.12),
        ("mouth", l.mouth_centre.pos, az[0], 0.15),
        ("mouth 3/4", l.mouth_centre.pos, az[1], 0.15),
    ];
    let cw = 360u32;
    let mut c = Canvas::new(cw * cells.len() as u32, 2 * cw + 24, BG);
    label(&mut c, 4, 4, &host.stem, YELLOW);
    let whole = host_parts(&host.smooth, host.texture.as_ref(), None, None);
    let parts = composite(host, ins, &FacePose::default(), host.texture.as_ref());
    let hw = host.rig.head_width;
    for (k, (name, centre, azimuth, half)) in cells.iter().enumerate() {
        let v = View {
            azimuth_deg: *azimuth,
            centre: *centre,
            half_extent: half * hw,
        };
        let x = k as i32 * cw as i32;
        blit(&mut c, &render::render_parts(&whole, v, cw, 2, BG), x, 24);
        blit(
            &mut c,
            &render::render_parts(&parts, v, cw, 2, BG),
            x,
            24 + cw as i32,
        );
        c.text(x + 4, 28, 1, name, WHITE);
    }
    c
}

/// The views: centred between the eyes and the mouth.
fn view(host: &Host, azimuth: f32, half: f32) -> View {
    let l = &host.rig.landmarks;
    let eyes = v3::scale(v3::add(l.eye_left.pos, l.eye_right.pos), 0.5);
    View {
        azimuth_deg: azimuth,
        centre: v3::lerp(l.mouth_centre.pos, eyes, 0.45),
        half_extent: half * host.rig.head_width,
    }
}

/// The azimuth whose camera looks at the face from `dir` (a direction from the head to the
/// camera) - View's camera sits at (-sin a, -cos a).
fn azimuth_towards(dir: V3) -> f32 {
    (-dir[0]).atan2(-dir[1]).to_degrees()
}

fn face_azimuths(host: &Host) -> [f32; 3] {
    let f = host.rig.frame.forward;
    let front = azimuth_towards(f);
    let (up, side) = eye_axes(host);
    let _ = up;
    let side_az = azimuth_towards(side);
    let three = azimuth_towards(v3::normalize(v3::add(f, v3::scale(side, 0.75))));
    [front, three, side_az]
}

fn composite<'a>(
    host: &'a Host,
    ins: &'a Insert,
    pose: &FacePose,
    image: Option<&'a Image>,
) -> Vec<render::Part<'a>> {
    let posed = ins.posed(pose, eye_axes(host));
    let motion = ins.host_motion(&posed);
    let mut parts = host_parts(&ins.surface, image, Some(&ins.stitch), Some(&motion));
    parts.extend(ins.picture_parts(pose, eye_axes(host)));
    if std::env::var_os("HIDE_SKIN").is_some() {
        parts.retain(|p| !matches!(p.name.as_str(), "skin" | "host" | "strip"));
    }
    // FACE-02-16 diagnosis: every part but the insert's skin in a flat colour of its own.
    if std::env::var_os("PART_COLOURS").is_some() {
        for p in &mut parts {
            let c = match p.name.as_str() {
                "skin" => continue,
                "host" => [0.1, 0.2, 0.9],
                "strip" => [0.1, 0.9, 0.9],
                "teeth" => [0.9, 0.9, 0.1],
                "gums_tongue" => [0.1, 0.8, 0.1],
                "mouth_socket" => [0.9, 0.1, 0.9],
                _ => [0.9, 0.1, 0.1],
            };
            p.paint = render::Paint::Flat(c);
        }
    }
    if std::env::var_os("EYE_DEBUG").is_some() {
        for p in &mut parts {
            if p.name.starts_with("eyeball") {
                p.paint = render::Paint::Flat([1.0, 0.0, 1.0]);
            }
            if std::env::var_os("MOUTH_COLOURS").is_some() {
                match p.name.as_str() {
                    "gums_tongue" => p.paint = render::Paint::Flat([0.1, 0.8, 0.1]),
                    "mouth_socket" => p.paint = render::Paint::Flat([0.1, 0.2, 0.9]),
                    "teeth" => p.paint = render::Paint::Flat([0.9, 0.9, 0.1]),
                    _ => {}
                }
            }
            if p.name == "skin" && std::env::var_os("FLAT_SKIN").is_some() {
                p.paint = render::Paint::Flat([0.7, 0.6, 0.5]);
            }
        }
    }
    parts
}

fn label(c: &mut Canvas, x: i32, y: i32, s: &str, col: [u8; 4]) {
    c.text(x + 4, y + 4, 2, s, col);
}

fn neutral_compare(host: &Host, ins: &Insert) -> Canvas {
    let cell = 400u32;
    let mut c = Canvas::new(cell * 3, cell * 2 + 24, BG);
    c.text(
        4,
        4,
        2,
        &format!("{} - host ({:?}) | insert", host.stem, host.version.source),
        WHITE,
    );
    let az = face_azimuths(host);
    let whole = host_parts(&host.smooth, host.texture.as_ref(), None, None);
    let pose = FacePose::default();
    let comp = composite(host, ins, &pose, host.texture.as_ref());
    for (k, a) in az.iter().enumerate() {
        let v = view(host, *a, 0.85);
        let pic = render::render_parts(&whole, v, cell, 2, BG);
        blit(&mut c, &pic, k as i32 * cell as i32, 24);
        label(&mut c, k as i32 * cell as i32, 24, "HOST", YELLOW);
        let pic = render::render_parts(&comp, v, cell, 2, BG);
        blit(&mut c, &pic, k as i32 * cell as i32, 24 + cell as i32);
        label(
            &mut c,
            k as i32 * cell as i32,
            24 + cell as i32,
            "INSERT",
            YELLOW,
        );
    }
    c
}

fn shapes_sheet(host: &Host, ins: &Insert) -> Canvas {
    let cell = 300u32;
    let names = [
        "neutral",
        "jawOpen",
        "mouthClose",
        "mouthFunnel",
        "mouthPucker",
        "mouthSmile_L",
        "mouthSmile_R",
        "eyeBlink_L",
        "eyeBlink_R",
        "browInnerUp_L",
        "browInnerUp_R",
        "jawOpen 3/4",
    ];
    let mut c = Canvas::new(cell * 4, cell * 3 + 24, BG);
    c.text(
        4,
        4,
        2,
        &format!(
            "{} - shapes at weight 1 (mouthClose drawn with jawOpen 1)",
            host.stem
        ),
        WHITE,
    );
    let az = face_azimuths(host);
    for (k, name) in names.iter().enumerate() {
        let mut pose = FacePose::default();
        let mut azimuth = az[0];
        match *name {
            "neutral" => {}
            "jawOpen 3/4" => {
                pose = FacePose::one("jawOpen", 1.0);
                azimuth = az[1];
            }
            "mouthClose" => {
                pose = FacePose::one("jawOpen", 1.0);
                pose.weights.insert("mouthClose".into(), 1.0);
            }
            n => pose = FacePose::one(n, 1.0),
        }
        let parts = composite(host, ins, &pose, host.texture.as_ref());
        let pic = render::render_parts(&parts, view(host, azimuth, 0.62), cell, 2, BG);
        let (x, y) = (
            (k % 4) as i32 * cell as i32,
            (k / 4) as i32 * cell as i32 + 24,
        );
        blit(&mut c, &pic, x, y);
        label(&mut c, x, y, name, YELLOW);
    }
    c
}

/// The batch's verdict thresholds (ours, FACE-02-12).
const MAX_LANDMARK_RMS: f32 = 0.035;
const MAX_RIM_GAP: f32 = 0.005;
const MAX_BLINK_SEEN: usize = 5;
const MAX_PIERCE: f32 = 0.002;
const MAX_POKE: f32 = 0.02;

/// One head of the batch: a line of numbers with a verdict in `batch.tsv` and a cell picture
/// (neutral, both eyes closed, jaw 0.6, front) `cells/<stem>.png` for the contact sheet.
fn batch(out: &Path, host: &Host, ins: &Insert, template: &Template) {
    let s = &ins.stats;
    let f = v3::normalize(host.rig.frame.forward);
    let (_, side) = eye_axes(host);
    let mut blink = FacePose::default();
    blink.weights.insert("eyeBlink_L".into(), 1.0);
    blink.weights.insert("eyeBlink_R".into(), 1.0);
    let seen: usize = sf_facefit::lids::eye_cameras(f, side)
        .iter()
        .map(|c| ins.eyeball_seen(host, &blink, *c).0)
        .sum();
    // FACE-02-13: closed with the gaze down, as the driver hands it over.
    let mut down = blink.clone();
    for s in ["_L", "_R"] {
        down.weights.insert(format!("eyeLookDown{s}"), 0.8);
    }
    insert::apply_combination_rules(&mut down.weights);
    down.eye_pitch = -0.55 * sf_face::synth::gaze_hold(1.0);
    let seen_down: usize = sf_facefit::lids::eye_cameras(f, side)
        .iter()
        .map(|c| ins.eyeball_seen(host, &down, *c).0)
        .sum();
    let pierce = s
        .eyeball_fix
        .iter()
        .map(|e| e.pierce_after)
        .fold(0.0f32, f32::max);
    // FACE-02-15: crossings a camera sees (front, three-quarter) at jaw 1 and 0.6; a fold hidden
    // inside the mouth or under the chin is counted in the total but does not fail the head.
    let cams = sight_cameras(host);
    let jaw_sights: Vec<Vec<CrossingSight>> = [1.0f32, 0.6]
        .iter()
        .map(|w| ins.skin_crossings_seen(host, &jaw_pose(*w), &cams))
        .collect();
    let jaw_total: usize = jaw_sights.iter().map(Vec::len).sum();
    let jaw_x: usize = jaw_sights
        .iter()
        .map(|v| v.iter().filter(|c| c.counts()).count())
        .sum();
    let poke = s.poke.iter().map(|p| p.1.max(p.2)).fold(0.0f32, f32::max);
    // FACE-02-24: the share of the eye regions kept host geometry or the strip hides from the
    // front (a three-quarter camera sees a hood's edge over the far eye legitimately).
    let eye_cover = {
        let (a, b) = ins.eye_region_covered(host, f);
        a as f32 / b.max(1) as f32
    };
    // `COVER_WHERE=1`: the covered eye-region points and what hides them, per eye and coverer.
    if std::env::var_os("COVER_WHERE").is_some() {
        let (hits, total) = ins.eye_cover_hits(host, f);
        let (up, side) = eye_axes(host);
        let hw = ins.fit.head_width;
        let mut by: BTreeMap<String, (usize, f32, V3)> = BTreeMap::new();
        for h in &hits {
            let (k, c) = ins
                .eye_centres
                .iter()
                .enumerate()
                .min_by(|a, b| {
                    v3::len(v3::sub(h.point, *a.1)).total_cmp(&v3::len(v3::sub(h.point, *b.1)))
                })
                .unwrap();
            let d = v3::sub(h.point, *c);
            let key = format!("eye{k} {:?}", h.by);
            let e = by.entry(key).or_insert((0, 0.0, [0.0; 3]));
            e.0 += 1;
            e.1 += h.distance / hw;
            e.2 = v3::add(
                e.2,
                [
                    v3::dot(d, side) / hw,
                    v3::dot(d, up) / hw,
                    v3::dot(d, f) / hw,
                ],
            );
        }
        println!("COVER: {} of {total}", hits.len());
        for (k, (n, dist, at)) in &by {
            let m = 1.0 / *n as f32;
            println!(
                "  {k}: {n} points, mean distance {:.3} hw, at side/up/fwd {:.3?}",
                dist * m,
                v3::scale(*at, m)
            );
        }
    }
    // FACE-02-18: the pre-fit placement measure (pipeline::MAX_START_RMS_HW), last column.
    let start_rms =
        sf_facefit::pipeline::start_rms(template, &ins.fit.rotation, &ins.fit.landmarks);
    let mut fails = Vec::new();
    if s.fit.landmark_rms > MAX_LANDMARK_RMS {
        fails.push("landmarks");
    }
    if s.fit.rim_after > MAX_RIM_GAP {
        fails.push("rim");
    }
    if seen > MAX_BLINK_SEEN {
        fails.push("blink");
    }
    if pierce > MAX_PIERCE {
        fails.push("pierce");
    }
    if jaw_x > 0 {
        fails.push("jaw-crossing");
    }
    if poke > MAX_POKE {
        fails.push("poke");
    }
    if eye_cover > sf_facefit::pipeline::MAX_EYE_COVER {
        fails.push("eye-cover");
    }
    if host.rig_repair.failed {
        fails.push("rig");
    }
    // FACE-02-33: the mouth's inside seen from outside at rest (front, three-quarter, sides).
    let inner = ins.inner_seen_at_rest(host, &insert::inner_cameras(f, side));
    if inner.seen > sf_facefit::pipeline::MAX_INNER_SEEN {
        fails.push("mouth-seen");
    }
    // The eye checks alone (FACE-02-13): closed lids hide the eyeballs straight and with the
    // gaze down, and no eyeball pierces the skin at the gaze limit.
    let eyes_ok = seen <= MAX_BLINK_SEEN && seen_down <= MAX_BLINK_SEEN && pierce <= MAX_PIERCE;
    let line =
        format!(
        "{}\t{:?}\t{:.4}\t{:.5}\t{:.4}\t{:.4}\t{}\t{}\t{}\t{}\t{:.4}\t{}\t{:.4}\t{:.4}\t{:.4}\t{:.1}\t{}\t{}\t{}\t{:.3}\t{:.4}\t{:.3}\t{:.3}\t{:.4}\n",
        host.stem,
        host.version.source,
        s.fit.landmark_rms,
        s.fit.rim_after,
        s.seam_insert_edge,
        s.seam_host_edge,
        s.patch_segments,
        if eyes_ok { "eyes-ok" } else { "eyes-FAIL" },
        seen,
        seen_down,
        pierce,
        jaw_x,
        poke,
        s.mouth_fix.teeth_drop,
        s.eye_align[0].max(s.eye_align[1]),
        s.seconds,
        if fails.is_empty() { "ok".to_string() } else { fails.join(",") },
        host.rig_repair.label(),
        jaw_total,
        s.fit.sweep_fold_plain,
        start_rms / host.rig.head_width.max(1e-6),
        // FACE-02-22: the rim map's fold along the jaw's path, plain and as used.
        s.fit.rim_fold_plain,
        s.fit.rim_fold,
        eye_cover
    );
    // FACE-02-30: per eye, FACE-02-12's iris, the iris now (both as drawn, rgb) and the iris
    // samples found, appended after the verdict columns.
    let rgb = |c: [f32; 3]| format!("{:.3},{:.3},{:.3}", c[0], c[1], c[2]);
    let mut line = line.trim_end().to_string();
    for e in &s.eye_paint {
        line += &format!("\t{}\t{}\t{}", rgb(e.legacy), rgb(e.iris), e.iris_count);
    }
    line += &format!(
        "\t{}\t{}",
        inner.seen,
        inner.worst.map_or("-".into(), |w| format!(
            "{:.3},{:.3},{:.3}",
            w[0], w[1], w[2]
        ))
    );
    line.push('\n');
    let dir = out.join("iris");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{}.png", host.stem)),
        iris_sheet(host, ins).to_png().unwrap(),
    )
    .unwrap();
    use std::io::Write;
    let tsv = out.join(format!("batch_{}.tsv", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&tsv)
        .unwrap();
    file.write_all(line.as_bytes()).unwrap();
    print!("{line}");
    // The cell: three 200 px thumbnails and the stem.
    let cell = 200u32;
    let mut c = Canvas::new(cell * 3, cell + 20, BG);
    let az = face_azimuths(host)[0];
    let mut jaw = FacePose::one("jawOpen", 0.6);
    jaw.weights.insert("mouthClose".into(), 0.0);
    for (k, pose) in [FacePose::default(), blink, jaw].iter().enumerate() {
        let parts = composite(host, ins, pose, host.texture.as_ref());
        let pic = render::render_parts(&parts, view(host, az, 0.62), cell, 2, BG);
        blit(&mut c, &pic, k as i32 * cell as i32, 20);
    }
    let col = if fails.is_empty() {
        WHITE
    } else {
        [255, 80, 80, 255]
    };
    let name: String = host
        .stem
        .trim_start_matches("figure_")
        .chars()
        .take(46)
        .collect();
    c.text(3, 3, 1, &name, col);
    let dir = out.join("cells");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{}.png", host.stem)), c.to_png().unwrap()).unwrap();
}

/// The eye poses of the eyes sheet: (label, pose).
fn eye_poses() -> Vec<(&'static str, FacePose)> {
    let both = |name: &str, w: f32| {
        let mut p = FacePose::default();
        for side in ["_L", "_R"] {
            p.weights.insert(format!("{name}{side}"), w);
        }
        p
    };
    // The driver's gaze: weight 0.8 at the 0.55 rad limit (FACE-02-11 8, FACE-02-20 3).
    let look = |up: f32, left: f32| {
        let mut p = FacePose::default();
        let w = 0.8;
        if up > 0.0 {
            p = both("eyeLookUp", w);
        } else if up < 0.0 {
            p = both("eyeLookDown", w);
        }
        if left != 0.0 {
            // Toward the figure's left: the left eye looks out, the right eye in.
            let (l, r) = if left > 0.0 {
                ("eyeLookOut_L", "eyeLookIn_R")
            } else {
                ("eyeLookIn_L", "eyeLookOut_R")
            };
            p.weights.insert(l.into(), w);
            p.weights.insert(r.into(), w);
        }
        p.eye_pitch = up * 0.55;
        p.eye_yaw = left * 0.55;
        p
    };
    // The weights as the driver hands them over (its combination rules, FACE-02-13).
    let mut list = vec![
        ("open", FacePose::default()),
        ("blink 0.5", both("eyeBlink", 0.5)),
        ("blink 1", both("eyeBlink", 1.0)),
        ("squint 1", both("eyeSquint", 1.0)),
        ("wide 1", both("eyeWide", 1.0)),
        ("look up", look(1.0, 0.0)),
        ("look down", look(-1.0, 0.0)),
        ("look left", look(0.0, 1.0)),
        ("look right", look(0.0, -1.0)),
        ("down + blink", {
            let mut p = look(-1.0, 0.0);
            for s in ["_L", "_R"] {
                p.weights.insert(format!("eyeBlink{s}"), 1.0);
            }
            p
        }),
    ];
    for (_, p) in &mut list {
        insert::apply_combination_rules(&mut p.weights);
        let blink = ["eyeBlink_L", "eyeBlink_R"]
            .iter()
            .map(|n| p.weights.get(*n).copied().unwrap_or(0.0))
            .fold(0.0f32, f32::max);
        let hold = sf_face::synth::gaze_hold(blink);
        p.eye_yaw *= hold;
        p.eye_pitch *= hold;
    }
    list
}

/// Close-ups of both eyes: each pose from the front (top) and three-quarter (bottom).
fn eyes_sheet(host: &Host, ins: &Insert) -> Canvas {
    let poses = eye_poses();
    let (cw, ch) = (360u32, 200u32);
    let cols = 5u32;
    let rows = (poses.len() as u32).div_ceil(cols) * 2;
    let mut c = Canvas::new(cw * cols, ch * rows + 24, BG);
    c.text(
        4,
        4,
        2,
        &format!("{} - eyes: front / three-quarter", host.stem),
        WHITE,
    );
    let az = face_azimuths(host);
    // Framed on the insert's eyeballs (FACE-01's eye landmarks sit on the brows of some heads).
    let eyes = v3::add(
        v3::scale(v3::add(ins.eye_centres[0], ins.eye_centres[1]), 0.5),
        v3::scale(ins.forward, 0.08 * host.rig.head_width),
    );
    for (k, (name, pose)) in poses.iter().enumerate() {
        let parts = composite(host, ins, pose, host.texture.as_ref());
        for (r, a) in [az[0], az[1]].into_iter().enumerate() {
            let v = View {
                azimuth_deg: a,
                centre: eyes,
                half_extent: 0.36 * host.rig.head_width,
            };
            let pic = render::render_parts(&parts, v, cw, 2, BG);
            // Keep the middle band (the eyes).
            let mut band = Canvas::new(cw, ch, BG);
            blit(&mut band, &pic, 0, -((cw - ch) as i32) / 2);
            let x = (k as u32 % cols) as i32 * cw as i32;
            let y = 24 + ((k as u32 / cols) * 2 + r as u32) as i32 * ch as i32;
            blit(&mut c, &band, x, y);
            label(&mut c, x, y, name, YELLOW);
        }
    }
    c
}

/// FACE-02-16 close-ups at full size for the small flaws: closed eyes front and three-quarter,
/// the nose from below the front, the lips at neutral, the mouth at `jawOpen` 1 and the cheek.
/// The fix sheet (FACE-02-24): rows front, three-quarter and side; columns the host, the insert
/// at rest, at `jawOpen` 1 and at 0.6.
fn fix_sheet(host: &Host, ins: &Insert) -> Canvas {
    let cell = 420u32;
    let az = face_azimuths(host);
    let mut c = Canvas::new(cell * 4, cell * 3 + 24, BG);
    c.text(
        4,
        4,
        2,
        &format!("{} - host | rest | jaw 1 | jaw 0.6", host.stem),
        WHITE,
    );
    let whole = host_parts(&host.smooth, host.texture.as_ref(), None, None);
    let poses = [FacePose::default(), jaw_pose(1.0), jaw_pose(0.6)];
    for (row, a) in az.iter().enumerate() {
        let v = view(host, *a, 0.6);
        let y = 24 + row as i32 * cell as i32;
        blit(&mut c, &render::render_parts(&whole, v, cell, 2, BG), 0, y);
        for (k, pose) in poses.iter().enumerate() {
            let parts = composite(host, ins, pose, host.texture.as_ref());
            let pic = render::render_parts(&parts, v, cell, 2, BG);
            blit(&mut c, &pic, (k as i32 + 1) * cell as i32, y);
        }
    }
    c
}

fn close_sheet(host: &Host, ins: &Insert) -> Canvas {
    let hw = host.rig.head_width;
    let l = &host.rig.landmarks;
    let az = face_azimuths(host);
    let mut blink = FacePose::default();
    for s in ["_L", "_R"] {
        blink.weights.insert(format!("eyeBlink{s}"), 1.0);
    }
    let eye = |k: usize| v3::add(ins.eye_centres[k], v3::scale(ins.forward, 0.08 * hw));
    let cheek = v3::lerp(l.nose_tip.pos, l.eye_left.pos, 0.5);
    let cheek = v3::add(cheek, v3::scale(host.rig.frame.right, 0.12 * hw));
    let cells: Vec<(&str, FacePose, V3, f32, f32)> = vec![
        (
            "blink 1 front",
            blink.clone(),
            v3::lerp(eye(0), eye(1), 0.5),
            az[0],
            0.3,
        ),
        ("blink 1 3/4", blink.clone(), eye(0), az[1], 0.16),
        ("blink 1 3/4 other", blink, eye(1), az[2], 0.16),
        ("nose", FacePose::default(), l.nose_tip.pos, az[0], 0.14),
        (
            "lips neutral",
            FacePose::default(),
            l.mouth_centre.pos,
            az[0],
            0.2,
        ),
        (
            "jawOpen 1 / cheek",
            jaw_pose(1.0),
            v3::lerp(l.mouth_centre.pos, cheek, 0.4),
            az[1],
            0.3,
        ),
    ];
    let (cw, ch) = (600u32, 420u32);
    let mut c = Canvas::new(cw * 3, ch * 2 + 24, BG);
    c.text(4, 4, 2, &format!("{} - close-ups", host.stem), WHITE);
    for (k, (name, pose, centre, a, half)) in cells.into_iter().enumerate() {
        let parts = composite(host, ins, &pose, host.texture.as_ref());
        let v = View {
            azimuth_deg: a,
            centre,
            half_extent: half * hw,
        };
        let pic = render::render_parts(&parts, v, cw, 2, BG);
        let mut band = Canvas::new(cw, ch, BG);
        blit(&mut band, &pic, 0, -((cw - ch) as i32) / 2);
        let (x, y) = ((k % 3) as i32 * cw as i32, 24 + (k / 3) as i32 * ch as i32);
        blit(&mut c, &band, x, y);
        label(&mut c, x, y, name, YELLOW);
    }
    c
}

/// The whole face at portrait distance (FACE-02-14): neutral and blink 1 side by side, front
/// (top) and three-quarter (bottom), in the renderer's key light (a light from above and
/// beside the camera over a third of ambient - the game's portrait light is a sun over ambient).
fn portrait_pair(host: &Host, ins: &Insert) -> Canvas {
    let poses: Vec<(&str, FacePose)> = eye_poses()
        .into_iter()
        .filter(|(name, _)| matches!(*name, "open" | "blink 1"))
        .collect();
    let cell = 480u32;
    let mut c = Canvas::new(cell * 2, cell * 2 + 24, BG);
    c.text(
        4,
        4,
        2,
        &format!("{} - portrait: neutral | blink 1", host.stem),
        WHITE,
    );
    let az = face_azimuths(host);
    for (k, (name, pose)) in poses.iter().enumerate() {
        let parts = composite(host, ins, pose, host.texture.as_ref());
        for (r, a) in [az[0], az[1]].into_iter().enumerate() {
            let v = view(host, a, 0.62);
            let pic = render::render_parts(&parts, v, cell, 2, BG);
            let (x, y) = (k as i32 * cell as i32, 24 + r as i32 * cell as i32);
            blit(&mut c, &pic, x, y);
            label(&mut c, x, y, name, YELLOW);
        }
    }
    c
}

/// Close-ups of the mouth and nose in speech poses: front (top) and three-quarter (bottom).
fn mouth_sheet(host: &Host, ins: &Insert) -> Canvas {
    let pose = |list: &[(&str, f32)]| {
        let mut p = FacePose::default();
        for (n, w) in list {
            p.weights.insert((*n).to_string(), *w);
        }
        p
    };
    let poses = [
        ("neutral", pose(&[])),
        ("jaw 0.3", pose(&[("jawOpen", 0.3)])),
        ("jaw 0.6", pose(&[("jawOpen", 0.6)])),
        (
            "jaw 0.6 close 0.6",
            pose(&[("jawOpen", 0.6), ("mouthClose", 0.6)]),
        ),
        (
            "P: press 0.9",
            pose(&[("mouthPress_L", 0.9), ("mouthPress_R", 0.9)]),
        ),
        (
            "OO: funnel+pucker",
            pose(&[("jawOpen", 0.2), ("mouthFunnel", 0.6), ("mouthPucker", 0.5)]),
        ),
        (
            "EE: stretch",
            pose(&[
                ("jawOpen", 0.15),
                ("mouthStretch_L", 0.5),
                ("mouthStretch_R", 0.5),
            ]),
        ),
        (
            "smile",
            pose(&[("mouthSmile_L", 0.7), ("mouthSmile_R", 0.7)]),
        ),
        (
            "F: lower lip in",
            pose(&[
                ("mouthRollLower", 0.6),
                ("mouthUpperUp_L", 0.2),
                ("mouthUpperUp_R", 0.2),
            ]),
        ),
        ("AA: jaw 0.8", pose(&[("jawOpen", 0.8)])),
    ];
    let (cw, ch) = (360u32, 240u32);
    let cols = 5u32;
    let mut c = Canvas::new(cw * cols, ch * 4 + 24, BG);
    c.text(
        4,
        4,
        2,
        &format!("{} - mouth: front / three-quarter", host.stem),
        WHITE,
    );
    let az = face_azimuths(host);
    let l = &host.rig.landmarks;
    let centre = v3::lerp(l.mouth_centre.pos, l.nose_tip.pos, 0.3);
    for (k, (name, p)) in poses.iter().enumerate() {
        let parts = composite(host, ins, p, host.texture.as_ref());
        for (r, a) in [az[0], az[1]].into_iter().enumerate() {
            let v = View {
                azimuth_deg: a,
                centre,
                half_extent: 0.36 * host.rig.head_width,
            };
            let pic = render::render_parts(&parts, v, cw, 2, BG);
            let mut band = Canvas::new(cw, ch, BG);
            blit(&mut band, &pic, 0, -((cw - ch) as i32) / 2);
            let x = (k as u32 % cols) as i32 * cw as i32;
            let y = 24 + ((k as u32 / cols) * 2 + r as u32) as i32 * ch as i32;
            blit(&mut c, &band, x, y);
            label(&mut c, x, y, name, YELLOW);
        }
    }
    c
}

fn mouth_open(host: &Host, ins: &Insert) -> Canvas {
    let cell = 400u32;
    let mut c = Canvas::new(cell * 3, cell * 2 + 24, BG);
    c.text(
        4,
        4,
        2,
        &format!("{} - jawOpen 1; bottom: cut along the midline", host.stem),
        WHITE,
    );
    let az = face_azimuths(host);
    let open = FacePose::one("jawOpen", 1.0);
    for (k, a) in az.iter().enumerate() {
        let parts = composite(host, ins, &open, host.texture.as_ref());
        let pic = render::render_parts(&parts, view(host, *a, 0.6), cell, 2, BG);
        blit(&mut c, &pic, k as i32 * cell as i32, 24);
        label(
            &mut c,
            k as i32 * cell as i32,
            24,
            ["front", "3/4", "side"][k],
            YELLOW,
        );
    }
    // Cutaways: the half on the camera's side removed, through the mouth centre.
    let (_, side) = eye_axes(host);
    let origin = host.rig.landmarks.mouth_centre.pos;
    let cut_az = azimuth_towards(side);
    for (k, (name, pose)) in [
        ("cut neutral", FacePose::default()),
        ("cut jawOpen 0.5", FacePose::one("jawOpen", 0.5)),
        ("cut jawOpen 1", open.clone()),
    ]
    .into_iter()
    .enumerate()
    {
        let parts = cut_parts(
            composite(host, ins, &pose, host.texture.as_ref()),
            origin,
            side,
        );
        let mut v = view(host, cut_az, 0.6);
        // Centred on the mouth and the jaw below it.
        v.centre = v3::sub(
            origin,
            v3::scale(eye_axes(host).0, 0.2 * host.rig.head_width),
        );
        let pic = render::render_parts(&parts, v, cell, 2, BG);
        blit(&mut c, &pic, k as i32 * cell as i32, 24 + cell as i32);
        label(
            &mut c,
            k as i32 * cell as i32,
            24 + cell as i32,
            name,
            YELLOW,
        );
    }
    c
}

fn bake_debug(host: &Host, ins: &Insert) -> Canvas {
    let cell = 400u32;
    let mut c = Canvas::new(cell * 3, cell * 2 + 24, BG);
    c.text(
        4,
        4,
        2,
        &format!(
            "{} - bake check: host checker + landmark dots | insert",
            host.stem
        ),
        WHITE,
    );
    let checker = insert::checker_for(host);
    let az = face_azimuths(host);
    let whole = host_parts(&host.smooth, Some(&checker), None, None);
    let comp = composite(host, ins, &FacePose::default(), Some(&checker));
    for (k, a) in az.iter().enumerate() {
        let v = view(host, *a, 0.75);
        blit(
            &mut c,
            &render::render_parts(&whole, v, cell, 1, BG),
            k as i32 * cell as i32,
            24,
        );
        blit(
            &mut c,
            &render::render_parts(&comp, v, cell, 1, BG),
            k as i32 * cell as i32,
            24 + cell as i32,
        );
    }
    c
}

fn report(host: &Host, ins: &Insert) -> String {
    let s = &ins.stats;
    let r = &s.fit;
    let mut o = String::new();
    o += &format!(
        "{} (head width {:.4} units, template scale {:.5} units/cm)\n",
        host.stem, host.rig.head_width, s.scale
    );
    o += &format!(
        "  jaw path (FACE-02-15): field determinant min {:.3} plain, {:.3} used ({})\n",
        r.sweep_fold_plain,
        r.sweep_fold,
        if r.sweep_fold_plain < sf_facefit::fit::SWEEP_DET_MIN {
            "anchored"
        } else {
            "plain"
        }
    );
    let shape = sf_facefit::rigcheck::RigShape::of(&host.rig);
    o += &format!(
        "  rig (FACE-02-15): {}, eye span {:.3} hw, chin behind the nose {:.3} hw\n",
        host.rig_repair.label(),
        shape.eye_span,
        shape.chin_behind_nose
    );
    o += &format!(
        "  vertices {} triangles {}; per part:",
        s.vertices, s.triangles
    );
    for (p, n) in &s.vertices_per_part {
        o += &format!(" {} {n},", p.label());
    }
    o += "\n";
    o += &format!(
        "  fit (head widths): landmarks rms {:.4} max {:.4}; skin-to-host mean {:.4} p95 {:.4} max {:.4}; rim {:.4} -> {:.5}; |beta| max {:.2}\n",
        r.landmark_rms, r.landmark_max, r.surface_mean, r.surface_p95, r.surface_max, r.rim_before, r.rim_after, r.beta_max
    );
    for e in &ins.fit.eyes {
        let (up, side) = eye_axes(host);
        let c = ins
            .eye_centres
            .iter()
            .copied()
            .min_by(|a, b| {
                v3::len(v3::sub(*a, e.position)).total_cmp(&v3::len(v3::sub(*b, e.position)))
            })
            .unwrap();
        let d = v3::sub(e.position, c);
        let hw = host.rig.head_width;
        o += &format!(
            "    painted eye: moved {:.3} hw, confidence {:.1}, from its eyeball side {:.3} up {:.3}{}\n",
            e.shift,
            e.confidence,
            v3::dot(d, side) / hw,
            v3::dot(d, up) / hw,
            if e.confidence >= sf_facefit::fit::MIN_EYE_CONFIDENCE {
                ""
            } else {
                " (kept FACE-01's)"
            }
        );
    }
    for l in &ins.fit.landmarks {
        let mut p = [0.0f32; 3];
        for v in &l.ict {
            p = v3::add(p, ins.fit.positions[*v as usize]);
        }
        p = v3::scale(p, 1.0 / l.ict.len() as f32);
        o += &format!(
            "    {:<13} {:.4}\n",
            l.name,
            v3::len(v3::sub(p, l.target)) / host.rig.head_width
        );
    }
    o += &format!(
        "  bake: {} texels covered, {} projected, {} filled; host triangles removed {}, strip {} triangles, widest strip edge {:.4} hw\n",
        s.bake_covered, s.bake_projected, s.bake_filled, s.host_removed, s.strip_triangles, s.strip_widest
    );
    o += &format!(
        "  jawOpen: chin travel {:.3} hw, lower teeth travel {:.3} hw; eyeLook moves eyeballs: {}\n",
        s.chin_travel, s.lower_teeth_travel, s.eye_look_moves_eyeballs
    );
    o += &format!(
        "  host {:?} (face submesh {}, {} host triangles, file {:016x}); surface {} triangles\n",
        host.version.source,
        host.version.face_submesh,
        host.version.host_triangles(),
        host.version.file_hash,
        host.smooth.triangles.len()
    );
    o += &format!(
        "  seam density (hw): insert rim edge {:.4}, host edge in band {:.4} ({} -> {} triangles)\n",
        s.seam_insert_edge, s.seam_host_edge, s.seam_host_triangles.0, s.seam_host_triangles.1
    );
    o += &format!(
        "  patch: {} host triangles split {}x per edge; hidden host-file triangles {}; surface {} triangles\n",
        s.patch_host_triangles,
        s.patch_segments,
        ins.hidden_host.len(),
        ins.surface.triangles.len()
    );
    for (k, (e, l)) in s.eyeball_fix.iter().zip(&s.lid_seal).enumerate() {
        o += &format!(
            "  eye {}: aligned {:.4} hw, rigid rms {:.4} hw, back {:.4} hw, scale {:.2}, gaze pierce {:.4} -> {:.4}; blink 1 eyeball seen {} -> {} ({:?})\n",
            ["L", "R"][k], s.eye_align[k], e.rigid_rms, e.back, e.scale, e.pierce_before, e.pierce_after, l.seen_before, l.seen_after,
            l
        );
        let r = &s.eye_regions[k];
        o += &format!(
            "  eye unit {}: scale {:.3}, opening width {:.4} hw, shift onto paint {:.4} hw, fit bend rms {:.4} hw, core {} / fade {} vertices\n",
            ["L", "R"][k], r.scale, r.width, r.shift, r.bend_rms, r.core, r.fade
        );
    }
    let m = &s.mouth_fix;
    o += &format!(
        "  mouth: upper incisal edge {:.4} hw from the lip line, teeth dropped {:.4}; tongue top {:.4} above the lower edge ({} vertices), dropped {:.4}, flattened at jawOpen 1 by {:.4}\n",
        m.upper_tip_before, m.teeth_drop, m.tongue_above_before, m.tongue_vertices, m.tongue_drop, m.tongue_flatten
    );
    o += &format!(
        "  mouth depth (FACE-02-25): factors {:?}, lift {} (FACE-02-32), inner poke before {:.4} hw, inner seen at rest before {} (FACE-02-33)\n",
        s.mouth_depth, s.mouth_lift, s.mouth_poke_before, s.mouth_seen_before
    );
    {
        let f = v3::normalize(host.rig.frame.forward);
        let (_, side) = eye_axes(host);
        let three = v3::normalize(v3::add(f, v3::scale(side, 0.75)));
        let three_r = v3::normalize(v3::sub(f, v3::scale(side, 0.75)));
        o += "  eyeballs seen (seen/facing) front, 3/4 left, 3/4 right:";
        for (name, pose) in eye_poses() {
            let a = ins.eyeball_seen(host, &pose, f);
            let b = ins.eyeball_seen(host, &pose, three);
            let c = ins.eyeball_seen(host, &pose, three_r);
            o += &format!(" {name} {}/{} {}/{} {}/{};", a.0, a.1, b.0, b.1, c.0, c.1);
        }
        o += "\n";
    }
    o += &format!("  neutral skin self-crossings {}\n", s.neutral_crossings);
    o += "  poke-through (hw), neutral / jawOpen:";
    for (p, a, b) in &s.poke {
        o += &format!(" {} {a:.4}/{b:.4},", p.label());
    }
    o += "\n";
    o += "  shape            max hw   max mm  skin-x inner-x | template skin-x inner-x\n";
    for (name, st) in &s.shapes {
        o += &format!(
            "  {:<16} {:.3}  {:6.1}  {:6} {:6} | {:6} {:6}\n",
            name,
            st.max_delta_hw,
            st.max_delta_mm,
            st.skin_crossings,
            st.inner_crossings,
            st.template_skin_crossings,
            st.template_inner_crossings
        );
    }
    o += &format!("  build {:.1}s\n", s.seconds);
    o
}

/// A spoken line about ten seconds long, with its text.
fn pick_line(corpus: &Path) -> Option<(PathBuf, Option<String>)> {
    let texts = std::env::var_os("SPELLFORCE_INSTALL")
        .and_then(|i| {
            sf_data::Database::load(&PathBuf::from(i).join("data").join("GameData.cff")).ok()
        })
        .map(|db| sf_face::texts::tag_texts(&db, 1))
        .unwrap_or_default();
    // A male voice (all three heads are men): the hero's lines first, then the NPC lines.
    let mut files = Vec::new();
    for dir in ["sound/speech/male", "sound/speech"] {
        let mut list: Vec<_> = std::fs::read_dir(corpus.join(dir))
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "mp3"))
            .filter(|p| std::fs::metadata(p).is_ok_and(|m| (155_000..200_000).contains(&m.len())))
            .collect();
        list.sort();
        files.extend(list);
    }
    for f in &files {
        let tag = f.file_stem()?.to_string_lossy().to_ascii_lowercase();
        if let Some(t) = texts.get(&tag) {
            return Some((f.clone(), Some(t.clone())));
        }
    }
    files.first().map(|f| (f.clone(), None))
}

fn talk(corpus: &Path, host: &Host, ins: &Insert, out: &Path) {
    let Some((clip, text)) = pick_line(corpus) else {
        println!("  no line");
        return;
    };
    let bytes = std::fs::read(&clip).unwrap();
    let mono = Mono::from_decoded(&sf_audio::decode::decode(&bytes).unwrap());
    let analysis = analyse_with_text(&mono, fnv1a64(&bytes), text.as_deref());
    let lib = PoseLibrary::builtin().unwrap();
    let curves = Curves::build(&lib, &analysis.track);
    println!(
        "  line {}: {:.2}s, text {:?}",
        clip.display(),
        mono.seconds(),
        text.as_deref()
            .map(|t| t.chars().take(60).collect::<String>())
    );
    let frames = out.join(format!("frames_{}", host.stem));
    let _ = std::fs::remove_dir_all(&frames);
    std::fs::create_dir_all(&frames).unwrap();
    let az = face_azimuths(host);
    let a = az[0] + 0.25 * (az[1] - az[0]);
    let known: BTreeMap<&str, ()> = EXPRESSIONS.iter().map(|n| (*n, ())).collect();
    for i in 0..250u32 {
        let now = i as f32 / 25.0;
        let p = face_at(&curves, now, 11, None);
        let mut pose = FacePose::default();
        for name in SHAPES {
            let w = p.weights.get(name);
            if w > 0.0 && known.contains_key(name) {
                pose.weights.insert(name.to_string(), w);
            }
        }
        pose.eye_yaw = p.eyes.yaw;
        pose.eye_pitch = p.eyes.pitch;
        insert::apply_combination_rules(&mut pose.weights);
        let parts = composite(host, ins, &pose, host.texture.as_ref());
        // The face and a close-up of the mouth and eyes, side by side.
        let mut pic = Canvas::new(1024, 512, BG);
        blit(
            &mut pic,
            &render::render_parts(&parts, view(host, a, 0.7), 512, 2, BG),
            0,
            0,
        );
        blit(
            &mut pic,
            &render::render_parts(&parts, view(host, a, 0.38), 512, 2, BG),
            512,
            0,
        );
        pic.text(6, 6, 2, &format!("{} {:.2}s", host.stem, now), WHITE);
        std::fs::write(frames.join(format!("f{i:04}.png")), pic.to_png().unwrap()).unwrap();
    }
    let mp4 = out.join(format!("{}_talk.mp4", host.stem));
    let status = std::process::Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-framerate", "25", "-i"])
        .arg(frames.join("f%04d.png"))
        .arg("-i")
        .arg(&clip)
        .args([
            "-af", "apad", "-t", "10", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
        ])
        .arg(&mp4)
        .status();
    println!("  {} ({status:?})", mp4.display());
    let _ = std::fs::remove_dir_all(&frames);
}
