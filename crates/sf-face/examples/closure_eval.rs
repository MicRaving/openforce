// SPDX-License-Identifier: GPL-3.0-or-later
//! The closure hit rate of the lipsync analyser before (audio only) and after (text-guided) on a
//! sample of voice lines. `closure_eval out_dir [lines] [pictures]` with `SPELLFORCE_CORPUS`
//! (the unpacked tree) and `SPELLFORCE_INSTALL` (for `data/GameData.cff`) set. A tool, not a
//! gate. See FACE-01-12 for the definitions.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::align::{align, closure_core, closure_support};
use sf_face::dsp::Mono;
use sf_face::g2p::{self, Token};
use sf_face::lipsync::{analyse_with_text, Analysis, Levels};
use sf_face::track::{fnv1a64, Viseme};
use std::path::PathBuf;

/// Runs of MBP in the 100 Hz viseme stream.
fn mbp_runs(v: &[Viseme]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        if v[i] == Viseme::Mbp {
            let s = i;
            while i < v.len() && v[i] == Viseme::Mbp {
                i += 1;
            }
            out.push((s, i));
        } else {
            i += 1;
        }
    }
    out
}

fn overlaps(runs: &[(usize, usize)], a: usize, b: usize, slack: usize) -> bool {
    runs.iter().any(|&(s, e)| s < b + slack && e + slack > a)
}

fn pctile(v: &mut [f32], q: f32) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(((v.len().saturating_sub(1)) as f32 * q).round() as usize)
        .copied()
        .unwrap_or(0.0)
}

#[derive(Default)]
struct Tally {
    lines: usize,
    accepted: usize,
    expected: usize,
    old_hit: usize,
    new_hit: usize,
    supported: usize,
    old_runs: usize,
    old_false: usize,
    new_runs: usize,
    new_false: usize,
    old_pause: usize,
    new_pause: usize,
    old_proxy: f32,
    new_proxy: f32,
    cost_sum: f32,
    control_supported: usize,
    control_expected: usize,
    control_cost: f32,
    control_lines: usize,
    wins: usize,
    max_true: f32,
    min_other: f32,
    other_costs: Vec<f32>,
    true_costs: Vec<f32>,
}

fn main() {
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().unwrap());
    let want: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(60);
    let pics: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(4);
    std::fs::create_dir_all(&out).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let texts = sf_face::texts::tag_texts(&db, 1);

    // Candidate lines: a clip of the npc/male/female bank with a spoken text of 20+ letters
    // that asks for at least one closure, in a fixed order.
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
            let letters = toks.iter().filter(|t| matches!(t, Token::Phone(_))).count();
            if letters >= 20 && g2p::closure_count(&toks) >= 1 {
                cand.push((format!("{bank}/{tag}"), f, text.clone()));
            }
        }
    }
    let step = (cand.len() / want.max(1)).max(1);
    let picked: Vec<_> = cand.iter().step_by(step).take(want).cloned().collect();
    println!(
        "{} candidates, {} picked (every {step}th)",
        cand.len(),
        picked.len()
    );

    let mut t = Tally {
        min_other: f32::MAX,
        ..Tally::default()
    };
    let mut csv = String::from(
        "line,seconds,tokens,expected,accepted,sound_cost,old_hit,new_hit,supported,old_false,new_false,old_pause,new_pause\n",
    );
    let mut shown = 0;
    for (k, (name, path, text)) in picked.iter().enumerate() {
        let bytes = std::fs::read(path).unwrap();
        let Ok(decoded) = sf_audio::decode::decode(&bytes) else {
            continue;
        };
        let mono = Mono::from_decoded(&decoded);
        let hash = fnv1a64(&bytes);
        let old: Analysis = analyse_with_text(&mono, hash, None);
        let new: Analysis = analyse_with_text(&mono, hash, Some(text));
        let toks = g2p::tokens(text);
        let expected = g2p::closure_count(&toks);
        // The alignment of the true text, accepted or not, for the measurements.
        let speaker = 1.0;
        let reference = new
            .text
            .as_ref()
            .map(|a| a.aligned.clone())
            .or_else(|| align(&toks, &old.frames, &old.levels, speaker));
        t.lines += 1;
        t.expected += expected;
        let old_runs = mbp_runs(&old.visemes);
        let new_runs = mbp_runs(&new.visemes);
        t.old_runs += old_runs.len();
        t.new_runs += new_runs.len();
        t.old_proxy += (old_runs.len().min(expected)) as f32 / expected as f32;
        t.new_proxy += (new_runs.len().min(expected)) as f32 / expected as f32;
        let (mut oh, mut nh, mut sup, mut of, mut nf, mut op, mut np) = (0, 0, 0, 0, 0, 0, 0);
        let mut cost = f32::NAN;
        if let Some(al) = &reference {
            cost = al.sound_cost;
            t.true_costs.push(cost);
            if new.text.is_some() {
                t.accepted += 1;
                t.cost_sum += cost;
            }
            let windows: Vec<(usize, usize)> = toks
                .iter()
                .zip(&al.spans)
                .filter(|(tk, (a, b))| matches!(tk, Token::Phone(p) if p.is_closure()) && b > a)
                .map(|(_, &(a, b))| closure_core(&old.frames, a, b))
                .collect();
            for &(a, b) in &windows {
                oh += usize::from(overlaps(&old_runs, a, b, 3));
                nh += usize::from(overlaps(&new_runs, a, b, 3));
                sup += usize::from(closure_support(&old.frames, &old.levels, a, b));
            }
            let false_runs = |runs: &[(usize, usize)]| {
                runs.iter()
                    .filter(|&&(s, e)| !windows.iter().any(|&(a, b)| s < b + 3 && e + 3 > a))
                    .count()
            };
            of = false_runs(&old_runs);
            nf = false_runs(&new_runs);
            // Closures the alignment places in a pause (a gap between words, not in a sound).
            let pause_spans: Vec<(usize, usize)> = toks
                .iter()
                .zip(&al.spans)
                .filter(|(tk, (a, b))| matches!(tk, Token::Pause(_)) && b > a)
                .map(|(_, &s)| s)
                .collect();
            let in_pause = |runs: &[(usize, usize)]| {
                runs.iter()
                    .filter(|&&(s, e)| {
                        let mid = (s + e) / 2;
                        pause_spans.iter().any(|&(a, b)| mid >= a && mid < b)
                    })
                    .count()
            };
            op = in_pause(&old_runs);
            np = in_pause(&new_runs);
            t.old_hit += oh;
            t.new_hit += nh;
            t.supported += sup;
            t.old_false += of;
            t.new_false += nf;
            t.old_pause += op;
            t.new_pause += np;
            // Control: the same clip against the next line's text.
            let other = &picked[(k + 1) % picked.len()].2;
            let otoks = g2p::tokens(other);
            if let Some(oal) = align(&otoks, &old.frames, &old.levels, speaker) {
                t.control_lines += 1;
                t.control_cost += oal.sound_cost;
                t.wins += usize::from(cost < oal.sound_cost);
                t.max_true = t.max_true.max(cost);
                t.min_other = t.min_other.min(oal.sound_cost);
                t.other_costs.push(oal.sound_cost);
                for (tk, &(a, b)) in otoks.iter().zip(&oal.spans) {
                    if matches!(tk, Token::Phone(p) if p.is_closure()) && b > a {
                        let (ca, cb) = closure_core(&old.frames, a, b);
                        t.control_expected += 1;
                        t.control_supported +=
                            usize::from(closure_support(&old.frames, &old.levels, ca, cb));
                    }
                }
            }
        }
        csv += &format!(
            "{name},{:.2},{},{expected},{},{cost:.2},{oh},{nh},{sup},{of},{nf},{op},{np}\n",
            mono.seconds(),
            toks.len(),
            new.text.is_some()
        );
        if shown < pics {
            shown += 1;
            let tag = name.replace('/', "_");
            for (label, a) in [("old", &old), ("new", &new)] {
                let pic = sf_face::timeline::draw(&mono, a, &format!("{name} {label}"), text, 200);
                std::fs::write(
                    out.join(format!("{tag}_{label}.png")),
                    pic.to_png().unwrap(),
                )
                .unwrap();
            }
        }
        let _: &Levels = &old.levels;
    }
    std::fs::write(out.join("closure_eval.csv"), csv).unwrap();
    let pct = |a: usize, b: usize| 100.0 * a as f32 / b.max(1) as f32;
    let s = format!(
        "lines {} (alignment accepted {}, {:.0} %)\n\
         expected closures (g2p P/B/M): {}\n\
         letter proxy  (MBP segments / letters, per line mean): audio-only {:.0} %  text-guided {:.0} %\n\
         hit rate (an MBP within 30 ms of the aligned closure): audio-only {:.0} %  text-guided {:.0} %  [{}/{} -> {}/{}]\n\
         acoustic support of the aligned closures (silence/dip/murmur inside): {:.0} %  [control, same clips against another line's text: {:.0} %]\n\
         false closures (MBP not at an expected one): audio-only {} of {} runs  text-guided {} of {} runs\n\
         closures inside pauses: audio-only {}  text-guided {}\n\
         mean sound cost: true text {:.2}, other text {:.2}; true < other on {}/{} lines\n\
         sound cost percentiles (10/50/90) true {:.2}/{:.2}/{:.2}  other {:.2}/{:.2}/{:.2}\n",
        t.lines,
        t.accepted,
        pct(t.accepted, t.lines),
        t.expected,
        100.0 * t.old_proxy / t.lines.max(1) as f32,
        100.0 * t.new_proxy / t.lines.max(1) as f32,
        pct(t.old_hit, t.expected),
        pct(t.new_hit, t.expected),
        t.old_hit,
        t.expected,
        t.new_hit,
        t.expected,
        pct(t.supported, t.expected),
        pct(t.control_supported, t.control_expected),
        t.old_false,
        t.old_runs,
        t.new_false,
        t.new_runs,
        t.old_pause,
        t.new_pause,
        t.cost_sum / t.accepted.max(1) as f32,
        t.control_cost / t.control_lines.max(1) as f32,
        t.wins,
        t.control_lines,
        pctile(&mut t.true_costs, 0.1),
        pctile(&mut t.true_costs, 0.5),
        pctile(&mut t.true_costs, 0.9),
        pctile(&mut t.other_costs, 0.1),
        pctile(&mut t.other_costs, 0.5),
        pctile(&mut t.other_costs, 0.9),
    );
    print!("{s}");
    std::fs::write(out.join("closure_eval.txt"), s).unwrap();
}
