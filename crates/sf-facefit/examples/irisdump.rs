// SPDX-License-Identifier: GPL-3.0-or-later
//! The painted-eye read (FACE-02-30) in numbers: `irisdump <stem>...` with `SPELLFORCE_CORPUS`
//! set (and `OVERRIDE_DIR` as in `g0`). Per eye: the class grid (`.` outside, `s` skin, `w`
//! white, `d` dark, `I` iris), the iris and white read, and each sample's colour (rgb 0-99) on
//! the middle rows. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::Path;

use sf_facefit::eyepaint::{self, Class};
use sf_facefit::fit::FitOptions;
use sf_facefit::host::{self, Host};
use sf_facefit::ict::{Template, EXPRESSIONS};
use sf_facefit::insert::{self, Paint};

/// `irisdump --replay <dir>`: read every `<stem>.eyes` written with `DUMP_DIR` again and print
/// the pair's irises, so a change to the read is measured on every head in seconds.
fn replay(dir: &Path) {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .expect("dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "eyes"))
        .collect();
    files.sort();
    for f in files {
        let text = std::fs::read_to_string(&f).expect("eyes");
        let mut eyes = text.split("eye\n").skip(1).map(|block| {
            let mut lines = block.lines();
            let num = |s: &str| -> Vec<f32> {
                s.split_whitespace().map(|x| x.parse().unwrap()).collect()
            };
            let skin = num(lines.next().unwrap());
            let legacy = num(lines.next().unwrap());
            let colours = lines
                .map(|l| (l != "-").then(|| num(l)).map(|v| [v[0], v[1], v[2]]))
                .collect();
            let (cols, rows, _) = eyepaint::EyeSamples::offsets();
            (
                eyepaint::EyeSamples {
                    cols,
                    rows,
                    colours,
                },
                [skin[0], skin[1], skin[2]],
                [legacy[0], legacy[1], legacy[2]],
            )
        });
        let (a, b) = (eyes.next().unwrap(), eyes.next().unwrap());
        let pair = eyepaint::read_pair([a.0, b.0], [a.1, b.1], [a.2, b.2]);
        let pc = |c: [f32; 3]| c.map(|x| (x * 99.0).round() as i32);
        let stem = f.file_stem().unwrap().to_string_lossy().to_string();
        println!(
            "{stem} {:?} {:?} disc {}/{} mean {:?} pupil {:?} between {}/{} whites {}/{}",
            pc(pair[0].iris_raw),
            pc(pair[1].iris_raw),
            pair[0].disc,
            pair[1].disc,
            pc(pair[0].eye_mean),
            pair[0].pupil.map(|x| (x * 99.0).round() as i32),
            pair[0].between,
            pair[1].between,
            pair[0].whites,
            pair[1].whites
        );
        // `GRID=<part of a stem>`: the class grids and the brightness (0-9) of those heads.
        if std::env::var("GRID").is_ok_and(|g| stem.contains(&g)) {
            for e in &pair {
                let (cols, rows) = (e.samples.cols, e.samples.rows);
                for r in 0..rows {
                    let classes: String = (0..cols)
                        .map(|c| class_char(e.classes[r * cols + c]))
                        .collect();
                    let lums: String = (0..cols)
                        .map(|c| {
                            e.samples.colours[r * cols + c]
                                .map_or('-', |x| char::from(b'0' + (eyepaint::lum(x) * 9.99) as u8))
                        })
                        .collect();
                    println!("  {classes}  {lums}");
                }
                println!();
            }
        }
        // `HUE=<part of a stem>`: each sample as a hue letter (K dark, W grey, R, O, Y, G, C, B,
        // M) and its brightness digit, row-major from the top.
        if std::env::var("HUE").is_ok_and(|g| stem.contains(&g)) {
            for e in &pair {
                let (cols, rows) = (e.samples.cols, e.samples.rows);
                for r in 0..rows {
                    let line: String = (0..cols)
                        .map(|c| match e.samples.colours[r * cols + c] {
                            None => "..".to_string(),
                            Some(x) => {
                                let l = eyepaint::lum(x);
                                let hi = (l * 9.99) as u8;
                                let code = if l < 0.10 { 'K' } else { hue_char(x) };
                                format!("{code}{hi}")
                            }
                        })
                        .collect();
                    println!("  {line}");
                }
                println!();
            }
        }
    }
}

fn class_char(k: Class) -> char {
    match k {
        Class::Outside => '.',
        Class::Skin => 's',
        Class::White => 'w',
        Class::Dark => 'd',
        Class::Iris => 'I',
    }
}

/// A hue letter for a paint sample: K dark, W grey, else the dominant mix R, O, Y, G, C, B, M.
fn hue_char(c: [f32; 3]) -> char {
    let (r, g, b) = (c[0], c[1], c[2]);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    if hi <= 1e-3 || (hi - lo) / hi < 0.22 {
        return 'W';
    }
    if r >= g && g >= b {
        if g > 0.78 * r {
            'Y'
        } else if g > 0.4 * r {
            'O'
        } else {
            'R'
        }
    } else if r >= b && b > g {
        'M'
    } else if g >= r && r >= b {
        if r > 0.78 * g {
            'Y'
        } else {
            'G'
        }
    } else if g >= b && b > r {
        'C'
    } else if b >= g && g >= r {
        'B'
    } else if b >= r && r > g {
        'M'
    } else {
        'G'
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--replay") {
        replay(Path::new(&args[2]));
        return;
    }
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let template = Template::load(&host::ict_dir(), &EXPRESSIONS).expect("template");
    for stem in std::env::args().skip(1) {
        let mut h = match host::hd_dir() {
            Some(dir) => {
                Host::load_hd(&corpus, &stem, &dir).or_else(|_| Host::load(&corpus, &stem))
            }
            None => Host::load(&corpus, &stem),
        }
        .expect("host");
        if let Some(dir) = std::env::var_os("OVERRIDE_DIR") {
            if let Ok(text) = std::fs::read_to_string(Path::new(&dir).join(format!("{stem}.json")))
            {
                h.set_user_override(&text).expect("override");
            }
        }
        println!("{stem}");
        if std::env::var_os("LM").is_some() {
            let r = &h.rig;
            println!(
                "hw {:.4} frame fwd {:?} up {:?}",
                r.head_width, r.frame.forward, r.frame.up
            );
            let l = &r.landmarks;
            for (n, p) in [
                ("nose_tip", l.nose_tip.pos),
                ("chin", l.chin.pos),
                ("mouth_centre", l.mouth_centre.pos),
                ("mouth_left", l.mouth_left.pos),
                ("mouth_right", l.mouth_right.pos),
                ("upper_lip", l.upper_lip.pos),
                ("lower_lip", l.lower_lip.pos),
                ("eye_left", l.eye_left.pos),
                ("eye_right", l.eye_right.pos),
            ] {
                println!("  {n:13} {:8.4} {:8.4} {:8.4}", p[0], p[1], p[2]);
            }
            if let Some(b) = sf_facefit::orc::painted_teeth(&h) {
                let p = |s: f32, f: f32| b.point(s, f);
                println!(
                    "  painted teeth: centre {:?} top {:.4} bottom {:.4} hw, ends {:?}",
                    b.centre, b.top, b.bottom, b.ends
                );
                for (n, q) in [
                    ("top", p(0.0, 1.0)),
                    ("bottom", p(0.0, -1.0)),
                    ("end-", p(b.ends.0, 0.0)),
                    ("end+", p(b.ends.1, 0.0)),
                ] {
                    println!("  {n:13} {:8.4} {:8.4} {:8.4}", q[0], q[1], q[2]);
                }
            }
            continue;
        }
        let ins = insert::build(&template, &h, &FitOptions::default(), Paint::Texture);
        // `DUMP_DIR`: the samples for `--replay` (the cheek fallback is the eye's own skin).
        if let Some(dir) = std::env::var_os("DUMP_DIR") {
            let mut out = String::new();
            for e in &ins.stats.eye_paint {
                let skin = eyepaint::local_skin(&e.samples).map_or(e.legacy, |s| s.0);
                out.push_str("eye\n");
                for c in [skin, e.legacy] {
                    out.push_str(&format!("{} {} {}\n", c[0], c[1], c[2]));
                }
                for c in &e.samples.colours {
                    match c {
                        Some(c) => out.push_str(&format!("{} {} {}\n", c[0], c[1], c[2])),
                        None => out.push_str("-\n"),
                    }
                }
            }
            std::fs::write(Path::new(&dir).join(format!("{stem}.eyes")), out).expect("dump");
        }
        for (k, e) in ins.stats.eye_paint.iter().enumerate() {
            let pc = |c: [f32; 3]| c.map(|x| (x * 99.0).round() as i32);
            // The strict white test's count (FACE-02-34's fallback threshold).
            let (_, _, offsets) = eyepaint::EyeSamples::offsets();
            let ellipse =
                |x: f32, y: f32| (x / eyepaint::EYE_ELLIPSE.0).hypot(y / eyepaint::EYE_ELLIPSE.1);
            let mut lums: Vec<f32> = e
                .samples
                .colours
                .iter()
                .zip(&offsets)
                .filter(|(_, (x, y))| ellipse(*x, *y) <= 1.0)
                .filter_map(|(c, _)| c.map(eyepaint::lum))
                .collect();
            lums.sort_by(f32::total_cmp);
            let bright = lums
                .get(((lums.len().max(1) - 1) as f32 * 0.95).round() as usize)
                .copied()
                .unwrap_or(0.0);
            let strict = e
                .samples
                .colours
                .iter()
                .zip(&offsets)
                .filter(|(c, (x, y))| {
                    ellipse(*x, *y) <= 1.2
                        && c.is_some_and(|c| {
                            eyepaint::lum(c) >= eyepaint::WHITE_SHARE * bright
                                && eyepaint::chroma_distance(c, [1.0; 3]) < eyepaint::WHITE_CHROMA
                        })
                })
                .count();
            println!(
                "eye {k}: iris {:?} raw {:?} mean {:?} disc {} white {:?} n {} strict whites {strict}",
                pc(e.iris),
                pc(e.iris_raw),
                pc(e.eye_mean),
                e.disc,
                e.white.map(pc),
                e.iris_count
            );
            let (cols, rows) = (e.samples.cols, e.samples.rows);
            for r in 0..rows {
                let line: String = (0..cols)
                    .map(|c| match e.classes[r * cols + c] {
                        Class::Outside => '.',
                        Class::Skin => 's',
                        Class::White => 'w',
                        Class::Dark => 'd',
                        Class::Iris => 'I',
                    })
                    .collect();
                println!("  {line}");
            }
            if std::env::var_os("COLOURS").is_some() {
                for r in rows / 2 - 3..=rows / 2 + 3 {
                    let line: Vec<String> = (0..cols)
                        .step_by(2)
                        .map(|c| {
                            e.samples.colours[r * cols + c].map_or("--------".into(), |x| {
                                let [a, b, d] = pc(x);
                                format!(
                                    "{a:02}{b:02}{d:02}{:>2}",
                                    (eyepaint::lum(x) * 99.0) as i32 % 100
                                )
                            })
                        })
                        .collect();
                    println!("  r{r:02} {}", line.join(" "));
                }
            }
        }
    }
}
