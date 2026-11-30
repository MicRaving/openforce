// SPDX-License-Identifier: GPL-3.0-or-later
//! The shape curves of the driver under the viseme timeline, one PNG per voice line, for a sample
//! of the same eval set FACE-01-12 used (`examples/closure_eval.rs` picks it): every hundredth
//! banked line with a spoken text of 20+ sounds and at least one closure.
//!
//! `curve_plot <out_dir> [lines] [pictures]` with `SPELLFORCE_CORPUS` (the unpacked tree) and
//! `SPELLFORCE_INSTALL` (for `data/GameData.cff`) set. A tool, not a gate. It also measures the
//! two acceptance numbers of FACE-02-06 G4 and writes them to `curve_plot.txt`:
//! every expected closure reaching `mouthClose`/`mouthPress` >= 0.9, and how long before its
//! vowel a rounded class starts to round.
//!
//! Nothing it writes belongs in the repository: give it a directory under `target\`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::dsp::Mono;
use sf_face::g2p::{self, Token};
use sf_face::lipsync::analyse_with_text;
use sf_face::plot::{Canvas, Rgba};
use sf_face::synth::{Curves, PoseLibrary};
use sf_face::track::{fnv1a64, Class, LipTrack};
use std::path::PathBuf;

const BG: Rgba = [24, 26, 30, 255];
const GRID: Rgba = [64, 68, 76, 255];
const TEXT: Rgba = [225, 225, 225, 255];
const CAPTION: Rgba = [190, 190, 150, 255];

/// The curves drawn, in this order, with their colour.
const ROWS: [(&str, Rgba); 10] = [
    ("jawOpen", [80, 220, 130, 255]),
    ("mouthClose", [240, 80, 80, 255]),
    ("mouthPucker", [225, 110, 230, 255]),
    ("mouthFunnel", [170, 130, 245, 255]),
    ("mouthStretch_L", [90, 160, 255, 255]),
    ("mouthSmile_L", [250, 210, 90, 255]),
    ("cheekSquint_L", [250, 160, 90, 255]),
    ("browInnerUp_L", [200, 200, 200, 255]),
    ("tongueTipUp", [120, 240, 210, 255]),
    ("tongueTipOut", [240, 130, 170, 255]),
];

fn class_colour(c: Class) -> Rgba {
    match c {
        Class::Rest => [46, 46, 50, 255],
        Class::Mbp => [230, 60, 60, 255],
        Class::Fv => [240, 150, 40, 255],
        Class::Th => [235, 180, 90, 255],
        Class::Tdn => [150, 150, 150, 255],
        Class::L => [170, 190, 140, 255],
        Class::Sz => [240, 230, 60, 255],
        Class::Sh => [170, 220, 60, 255],
        Class::Kg => [130, 150, 150, 255],
        Class::R => [150, 170, 190, 255],
        Class::W => [200, 120, 240, 255],
        Class::Aa => [60, 200, 120, 255],
        Class::Ae => [80, 210, 170, 255],
        Class::Eh => [60, 200, 200, 255],
        Class::Iy => [80, 140, 240, 255],
        Class::Oh => [150, 90, 240, 255],
        Class::Uw => [230, 90, 220, 255],
        Class::Er => [190, 130, 200, 255],
    }
}

/// One line's picture: the text, the viseme strip with class labels, the prosody channels and the
/// shape curves.
fn draw(title: &str, text: &str, track: &LipTrack, lib: &PoseLibrary) -> Canvas {
    let secs = track.seconds().max(0.2);
    let px_per_second = 180.0;
    let left = 120;
    let width = left + (secs * px_per_second).ceil() as u32 + 20;
    let strip = (50.0, 96.0);
    let prosody = (110.0, 200.0);
    let top = 220.0;
    let row_h = 34.0;
    let height = (top + ROWS.len() as f32 * row_h + 30.0) as u32;
    let mut c = Canvas::new(width, height, BG);
    c.text(8, 6, 3, title, TEXT);
    c.text(8, 28, 2, text, CAPTION);
    let x_of = |t: f32| left as f32 + t * px_per_second;
    for s in 0..=(secs.ceil() as i32) {
        let x = x_of(s as f32);
        c.line(x, strip.0 - 6.0, x, height as f32 - 6.0, GRID);
        c.text(x as i32 + 2, height as i32 - 18, 2, &format!("{s}S"), TEXT);
    }
    // The class strip: one block per segment, labelled when the label fits.
    c.text(4, (strip.0 + strip.1) as i32 / 2, 2, "CLASS", TEXT);
    let mut last_label = -1000.0f32;
    for seg in &track.segments {
        let rate = f32::from(track.frame_rate.max(1));
        let x0 = x_of(seg.start as f32 / rate);
        let x1 = x_of(seg.range().end as f32 / rate);
        c.rect(
            x0 as i32,
            strip.0 as i32,
            (x1 as i32 - 1).max(x0 as i32),
            strip.1 as i32,
            class_colour(seg.class),
        );
        let label_w = 4.0 * 2.0 * seg.class.label().len() as f32;
        if x1 - x0 >= label_w && x0 >= last_label {
            c.text(
                x0 as i32 + 2,
                strip.1 as i32 + 6,
                2,
                seg.class.label(),
                TEXT,
            );
            last_label = x0 + label_w + 3.0;
        }
    }
    // Prosody: jaw (green), emphasis (white), loudness (blue).
    c.text(4, (prosody.0 + 20.0) as i32, 2, "PROSODY", TEXT);
    c.text(4, (prosody.0 + 40.0) as i32, 2, "jaw", [80, 220, 130, 255]);
    c.text(
        4,
        (prosody.0 + 60.0) as i32,
        2,
        "emph",
        [220, 220, 220, 255],
    );
    let (p0, p1) = prosody;
    c.line(left as f32, p1, width as f32 - 20.0, p1, GRID);
    let frames = track.frame_count().max(2);
    for ch in [
        (sf_face::track::Channel::JawOpen, [80, 220, 130, 255]),
        (sf_face::track::Channel::Emphasis, [220, 220, 220, 255]),
    ] {
        for f in 1..frames {
            let x0 = x_of((f - 1) as f32 / f32::from(track.frame_rate));
            let x1 = x_of(f as f32 / f32::from(track.frame_rate));
            let a = track.value(ch.0, f - 1);
            let b = track.value(ch.0, f);
            c.line(x0, p1 - a * (p1 - p0), x1, p1 - b * (p1 - p0), ch.1);
        }
    }
    // The shape curves.
    let curves = Curves::build(lib, track);
    c.text(4, top as i32 - 18, 2, "SHAPES", TEXT);
    for (k, (name, colour)) in ROWS.iter().enumerate() {
        let y1 = top + (k + 1) as f32 * row_h;
        let y0 = y1 - row_h + 4.0;
        c.text(6, (y0 + 10.0) as i32, 2, name, *colour);
        c.line(left as f32, y1, width as f32 - 20.0, y1, GRID);
        for f in 1..frames {
            let t0 = (f - 1) as f32 / f32::from(track.frame_rate);
            let t1 = f as f32 / f32::from(track.frame_rate);
            let a = curves.at(t0).get(name);
            let b = curves.at(t1).get(name);
            c.line(
                x_of(t0),
                y1 - a * (y1 - y0),
                x_of(t1),
                y1 - b * (y1 - y0),
                *colour,
            );
        }
    }
    c
}

/// The main lip shape of each vowel class: the one that defines it in the library.
fn lip_shape(c: Class) -> &'static str {
    match c {
        Class::Uw | Class::W => "mouthPucker",
        Class::Oh | Class::Er => "mouthFunnel",
        Class::Iy | Class::Ae | Class::Eh => "mouthStretch_L",
        _ => "mouthLowerDown_L",
    }
}

/// `(class, library weight)` of a shape, 0 when the class does not use it.
fn library_weight(lib: &PoseLibrary, c: Class, name: &str) -> f32 {
    let Some(index) = sf_face::synth::shape_index(name) else {
        return 0.0;
    };
    lib.class(c)
        .shapes
        .iter()
        .find(|(i, _)| *i == index)
        .map_or(0.0, |(_, w)| *w)
}

fn percentile(v: &mut [f32], q: f32) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(((v.len().saturating_sub(1)) as f32 * q).round() as usize)
        .copied()
        .unwrap_or(0.0)
}

/// One measured distribution: how many passed, and the percentiles of the ratio.
fn report(name: &str, ratios: &mut [(Class, f32)], pass: f32) -> String {
    if ratios.is_empty() {
        return format!("{name}: none\n");
    }
    let mut all: Vec<f32> = ratios.iter().map(|(_, r)| *r).collect();
    let ok = all.iter().filter(|r| **r >= pass).count();
    let mean = all.iter().sum::<f32>() / all.len() as f32;
    let mut out = format!(
        "{name}: {ok} of {} at or above {pass:.2}; mean {mean:.2}, 10/50/90 % = {:.2}/{:.2}/{:.2}\n",
        all.len(),
        percentile(&mut all, 0.1),
        percentile(&mut all, 0.5),
        percentile(&mut all, 0.9),
    );
    for c in [
        Class::Aa,
        Class::Ae,
        Class::Eh,
        Class::Iy,
        Class::Oh,
        Class::Uw,
        Class::Er,
    ] {
        let mut v: Vec<f32> = ratios
            .iter()
            .filter(|(k, _)| *k == c)
            .map(|(_, r)| *r)
            .collect();
        if v.is_empty() {
            continue;
        }
        let ok = v.iter().filter(|r| **r >= pass).count();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        out += &format!(
            "  {}: {ok} of {}, mean {mean:.2}, 10/50/90 % = {:.2}/{:.2}/{:.2}\n",
            c.label(),
            v.len(),
            percentile(&mut v, 0.1),
            percentile(&mut v, 0.5),
            percentile(&mut v, 0.9),
        );
    }
    out
}

fn main() {
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").expect("SPELLFORCE_CORPUS"));
    let install =
        PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("SPELLFORCE_INSTALL"));
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("out_dir"));
    let want: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(30);
    std::fs::create_dir_all(&out).unwrap();
    let lib = PoseLibrary::builtin().expect("the shipped pose library parses");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let texts = sf_face::texts::tag_texts(&db, 1);

    // The eval set of FACE-01-12: banked lines with a text of 20+ sounds and a closure, in a fixed
    // order, every `step`th of them.
    let mut cand: Vec<(String, PathBuf, String)> = Vec::new();
    for (bank, dir) in [
        ("npc", corpus.join("sound/speech")),
        ("male", corpus.join("sound/speech/male")),
        ("female", corpus.join("sound/speech/female")),
    ] {
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
            .unwrap_or_default();
        files.sort();
        for f in files {
            if f.extension().is_none_or(|e| e != "mp3") {
                continue;
            }
            let tag = f
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .to_ascii_lowercase();
            let Some(text) = texts.get(&tag) else {
                continue;
            };
            let toks = g2p::tokens(text);
            let sounds = toks.iter().filter(|t| matches!(t, Token::Phone(_))).count();
            if sounds >= 20 && g2p::closure_count(&toks) >= 1 {
                cand.push((format!("{bank}/{tag}"), f, text.clone()));
            }
        }
    }
    let step = (cand.len() / want.max(1)).max(1);
    let picked: Vec<_> = cand.iter().step_by(step).take(want).cloned().collect();
    println!(
        "{} candidates, {} picked (every {step}th), {} px/s",
        cand.len(),
        picked.len(),
        180
    );

    let mut closures = 0usize;
    let mut closed = 0usize;
    let mut leads_ms: Vec<f32> = Vec::new();
    let mut shares: Vec<f32> = Vec::new();
    let mut rounded_total = 0usize;
    let mut jaw_long: Vec<(Class, f32)> = Vec::new();
    let mut jaw_short: Vec<(Class, f32)> = Vec::new();
    let mut lip_long: Vec<(Class, f32)> = Vec::new();
    let mut lines = 0usize;
    let mut seconds = 0.0f32;
    let mut csv = String::from("line,seconds,segments,closures,closures_closed,round_leads_ms\n");
    for (name, path, text) in &picked {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let Ok(decoded) = sf_audio::decode::decode(&bytes) else {
            continue;
        };
        let mono = Mono::from_decoded(&decoded);
        let a = analyse_with_text(&mono, fnv1a64(&bytes), Some(text));
        let t = &a.track;
        lines += 1;
        seconds += mono.seconds();
        let curves = Curves::build(&lib, t);
        let rate = f32::from(t.frame_rate.max(1));
        // The vowels: does the jaw and the class's main lip shape reach the library's values at
        // the centre of the sound? FACE-02-06 G4's acceptance numbers.
        for s in &t.segments {
            if s.frames < 3 {
                continue;
            }
            let centre = (s.start as f32 + 0.5 * s.frames as f32) / rate;
            let w = curves.at(centre);
            if matches!(s.class, Class::Aa | Class::Ae | Class::Oh) {
                let want = lib.class(s.class).jaw;
                if want > 0.0 {
                    let ratio = w.get("jawOpen") / want;
                    if s.frames >= 4 {
                        jaw_long.push((s.class, ratio));
                    } else {
                        jaw_short.push((s.class, ratio));
                    }
                }
            }
            if s.frames >= 4
                && matches!(
                    s.class,
                    Class::Aa
                        | Class::Ae
                        | Class::Eh
                        | Class::Iy
                        | Class::Oh
                        | Class::Uw
                        | Class::Er
                )
            {
                let name = lip_shape(s.class);
                let want = library_weight(&lib, s.class, name);
                if want > 0.0 {
                    lip_long.push((s.class, w.get(name) / want));
                }
            }
        }
        // Closures.
        let mut line_closures = 0;
        let mut line_closed = 0;
        for s in t.segments.iter().filter(|s| s.class.is_closure()) {
            line_closures += 1;
            let mid = (s.start as f32 + 0.5 * s.frames as f32) / rate;
            let w = curves.at(mid);
            if w.get("mouthClose") >= 0.9 && w.get("mouthPress_L") >= 0.9 {
                line_closed += 1;
            }
        }
        // Rounding: does the round shape lead its vowel? For each rounded sound, its own peak
        // inside the span, how much of that peak the shape already has 60 ms before the onset,
        // and how long before the onset it reaches half of it.
        let mut line_leads = Vec::new();
        let round = |x: f32| {
            curves
                .at(x)
                .get("mouthPucker")
                .max(curves.at(x).get("mouthFunnel"))
        };
        for s in t
            .segments
            .iter()
            .filter(|s| matches!(s.class, Class::Oh | Class::Uw | Class::W | Class::Er))
        {
            let t0 = s.start as f32 / rate;
            let t1 = s.range().end as f32 / rate;
            let mut peak = 0.0f32;
            let mut x = t0;
            while x <= t1 {
                peak = peak.max(round(x));
                x += 0.005;
            }
            if peak < 0.05 {
                continue;
            }
            rounded_total += 1;
            shares.push((round(t0 - 0.06) / peak).clamp(0.0, 1.0));
            let mut lead = None;
            let mut x = (t0 - 0.2).max(0.0);
            while x <= t0 {
                if round(x) >= 0.5 * peak {
                    lead = Some(t0 - x);
                    break;
                }
                x += 0.005;
            }
            if let Some(lead) = lead {
                line_leads.push(lead * 1000.0);
                leads_ms.push(lead * 1000.0);
            }
        }
        closures += line_closures;
        closed += line_closed;
        let tag = name.replace('/', "_");
        let pic = draw(name, text, t, &lib);
        std::fs::write(out.join(format!("{tag}.png")), pic.to_png().unwrap()).unwrap();
        csv += &format!(
            "{name},{:.2},{},{line_closures},{line_closed},{:.0}\n",
            mono.seconds(),
            t.segments.len(),
            line_leads.iter().sum::<f32>() / line_leads.len().max(1) as f32
        );
        println!(
            "{name}: {:.2}s, {} segments, {line_closed}/{line_closures} closures, rounding lead {:.0} ms",
            mono.seconds(),
            t.segments.len(),
            line_leads.iter().sum::<f32>() / line_leads.len().max(1) as f32
        );
    }
    leads_ms.sort_by(f32::total_cmp);
    shares.sort_by(f32::total_cmp);
    let pick = |v: &[f32], q: f32| -> f32 {
        v.get(((v.len().saturating_sub(1)) as f32 * q).round() as usize)
            .copied()
            .unwrap_or(0.0)
    };
    let expected = closures.max(1) as f32;
    let jaw_report = report(
        "vowel jaw at the centre (AA/AE/OH vowels of 80 ms or more), ratio to the class's jaw",
        &mut jaw_long,
        0.8,
    );
    let jaw_short_report = report(
        "vowel jaw at the centre (the same vowels at 60-79 ms), ratio to the class's jaw",
        &mut jaw_short,
        0.6,
    );
    let lip_report = report(
        "main lip shape at the centre (vowels of 80 ms or more), ratio to the library value",
        &mut lip_long,
        0.75,
    );
    let summary = format!(
        "lines {lines} ({seconds:.1} s of speech, {:.2} s each)\n\
         closures (MBP segments): {closed} of {closures} reach mouthClose and mouthPress >= 0.9 \
         ({:.0} %)\n\
         rounding lead, half of the sound's own peak before its onset: mean {:.0} ms, \
         10/50/90 % = {:.0}/{:.0}/{:.0} ms, reached by {} of {rounded_total} rounded sounds\n\
         rounded shape 60 ms before the onset, share of the sound's own peak: mean {:.0} %, \
         10/50/90 % = {:.0}/{:.0}/{:.0} %, at least a quarter present on {} of {rounded_total}\n\
         {jaw_report}{jaw_short_report}{lip_report}",
        seconds / lines.max(1) as f32,
        100.0 * closed as f32 / expected,
        leads_ms.iter().sum::<f32>() / leads_ms.len().max(1) as f32,
        pick(&leads_ms, 0.1),
        pick(&leads_ms, 0.5),
        pick(&leads_ms, 0.9),
        leads_ms.len(),
        (100.0 * shares.iter().sum::<f32>() / shares.len().max(1) as f32),
        pick(&shares, 0.1) * 100.0,
        pick(&shares, 0.5) * 100.0,
        pick(&shares, 0.9) * 100.0,
        shares.iter().filter(|s| **s >= 0.25).count(),
    );
    std::fs::write(out.join("curve_plot.csv"), csv).unwrap();
    std::fs::write(out.join("curve_plot.txt"), &summary).unwrap();
    print!("{summary}");
}
