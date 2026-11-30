// SPDX-License-Identifier: GPL-3.0-or-later
//! Analyse speech clips and write their viseme timeline pictures and `.lip` tracks.
//! `lip_plot out_dir clip.mp3[=caption]...`. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::dsp::Mono;
use sf_face::lipsync::analyse_with_text;
use sf_face::track::fnv1a64;
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().unwrap());
    std::fs::create_dir_all(&out).unwrap();
    let texts = std::env::var_os("SPELLFORCE_INSTALL")
        .and_then(|i| {
            sf_data::Database::load(&PathBuf::from(i).join("data").join("GameData.cff")).ok()
        })
        .map(|db| sf_face::texts::tag_texts(&db, 1))
        .unwrap_or_default();
    for arg in args {
        let (path, caption) = arg.split_once('=').unwrap_or((&arg, ""));
        let path = PathBuf::from(path);
        let bytes = std::fs::read(&path).unwrap();
        let t0 = Instant::now();
        let decoded = sf_audio::decode::decode(&bytes).unwrap();
        let mono = Mono::from_decoded(&decoded);
        let t1 = Instant::now();
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        let looked = texts
            .get(&stem.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default();
        let caption = if caption.is_empty() {
            looked.as_str()
        } else {
            caption
        };
        // The text guides the analysis (FACE-01-12); `NOTEXT=1` gives the audio-only one.
        let guide =
            (!caption.is_empty() && std::env::var_os("NOTEXT").is_none()).then_some(caption);
        let a = analyse_with_text(&mono, fnv1a64(&bytes), guide);
        let t2 = Instant::now();
        let mut counts = std::collections::BTreeMap::new();
        for s in &a.track.segments {
            *counts.entry(s.viseme.label()).or_insert(0) += 1;
        }
        println!(
            "{stem}: {} Hz x{} {:.2}s decode {:?} analyse {:?} levels {:?} segments {} {:?}",
            decoded.sample_rate,
            decoded.channels,
            mono.seconds(),
            t1 - t0,
            t2 - t1,
            a.levels,
            a.track.segments.len(),
            counts
        );
        let lower = caption.to_ascii_lowercase();
        let labials = lower.matches(['m', 'b', 'p']).count();
        let fv = lower.matches(['f', 'v']).count();
        println!(
            "   text: {caption:?}  letters m/b/p {labials}, f/v {fv}; detected MBP {}, FV {}",
            counts.get("MBP").unwrap_or(&0),
            counts.get("FV").unwrap_or(&0)
        );
        let pic = sf_face::timeline::draw(&mono, &a, &stem, caption, 200);
        std::fs::write(out.join(format!("{stem}.png")), pic.to_png().unwrap()).unwrap();
        std::fs::write(out.join(format!("{stem}.lip")), a.track.encode()).unwrap();
    }
}
